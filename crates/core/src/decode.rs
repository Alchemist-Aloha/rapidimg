//! Magic-byte sniffing and dispatch to the fastest decoder per format.
//! Every path ends in a straight (not premultiplied) RGBA8 buffer; a frontend whose textures
//! take BGRA calls [`Decoded::to_bgra`] on the decode thread.

use crate::config::{self, RawMode};
use crate::source::is_raw_name;
use anyhow::{Result, anyhow, bail};
use rayon::prelude::*;
use std::io::Cursor;

/// Largest texture side we upload; bigger images are downscaled once on decode.
pub const MAX_TEXTURE: u32 = 16384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Final,
    RawPreview,
    RawFull,
}

#[derive(Debug, Clone, Default)]
pub struct ImageInfo {
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
    pub file_size: u64,
    pub color_space: String,
    pub exif: Vec<(&'static str, String)>,
}

pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// RGBA8 rows, or BGRA8 after [`Decoded::to_bgra`].
    pub pixels: Vec<u8>,
    /// Display time of `pixels` for animations.
    pub delay_ms: u32,
    /// Further animation frames (fully composited, same size), with their delays.
    pub more: Vec<(Vec<u8>, u32)>,
    pub info: ImageInfo,
    pub stage: Stage,
    /// Width a `Want::Full` decode would have when this texture was rendered or shrunk
    /// to fit the screen. Lets the viewer ask for more on zoom.
    pub full_width: Option<u32>,
}

/// Largest image we allocate pixels for (1 GiB of RGBA); bigger headers are rejected up front.
const MAX_PIXELS: u64 = 1 << 28;

/// Total pixel memory an animation may occupy before later frames are dropped.
const MAX_ANIM_BYTES: usize = 1 << 30;

impl Decoded {
    /// All frames as `(pixels, delay_ms)`, first frame first.
    pub fn take_frames(&mut self) -> Vec<(Vec<u8>, u32)> {
        let mut v = vec![(std::mem::take(&mut self.pixels), self.delay_ms)];
        v.append(&mut self.more);
        v
    }

    /// Swap R and B of every frame in place (GPUI's `RenderImage` is BGRA). Parallel.
    pub fn to_bgra(&mut self) {
        self.frames_mut().for_each(|f| rgba_to_bgra(f));
    }

    fn frames_mut(&mut self) -> impl Iterator<Item = &mut Vec<u8>> {
        std::iter::once(&mut self.pixels).chain(self.more.iter_mut().map(|f| &mut f.0))
    }

    /// Turn `(rgba, delay)` frames into an animated `Decoded` (frames beyond the memory cap are dropped).
    fn animated(
        w: u32,
        h: u32,
        frames: Vec<(Vec<u8>, u32)>,
        format: &'static str,
    ) -> Result<Decoded> {
        let per = (w as usize * h as usize * 4).max(1);
        let mut it = frames.into_iter().take((MAX_ANIM_BYTES / per).max(1));
        let (first, delay) = it
            .next()
            .ok_or_else(|| anyhow!("animation has no frames"))?;
        let mut d = rgba(w, h, first, format);
        d.delay_ms = delay;
        d.more = it.collect();
        Ok(d)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Whatever shows fastest given `raw.mode` (embedded preview for RAW); screen-sized when
    /// a display size is known.
    Fast,
    /// Source resolution; for RAW also the full sensor development.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fmt {
    Jpeg,
    Png,
    Gif,
    Webp,
    Jxl,
    Avif,
    Heif,
    Qoi,
    Psd,
    Hdr,
    Bmp,
    Tiff,
    Ico,
    Svg,
    Raw,
}

fn sniff(b: &[u8], name: &str) -> Option<Fmt> {
    if is_raw_name(name) {
        return Some(Fmt::Raw);
    }
    if is_svg(b, name) {
        return Some(Fmt::Svg);
    }
    let s = |p: &[u8]| b.starts_with(p);
    Some(match () {
        _ if s(&[0xFF, 0xD8, 0xFF]) => Fmt::Jpeg,
        _ if s(b"\x89PNG\r\n\x1a\n") => Fmt::Png,
        _ if s(b"GIF8") => Fmt::Gif,
        _ if b.len() > 12 && s(b"RIFF") && &b[8..12] == b"WEBP" => Fmt::Webp,
        _ if s(&[0xFF, 0x0A]) || s(b"\0\0\0\x0cJXL \r\n\x87\n") => Fmt::Jxl,
        _ if b.len() > 12 && &b[4..8] == b"ftyp" => {
            // Scan major + compatible brands inside the ftyp box.
            // Box length, kept inside the buffer (and >= 12, so `brands` is never inverted).
            let len = (u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
                .min(b.len().min(256))
                .max(12);
            let brands = &b[8..len];
            let has = |x: &[u8]| brands.chunks(4).any(|c| c == x);
            if has(b"avif") || has(b"avis") {
                Fmt::Avif
            } else if has(b"crx ") {
                Fmt::Raw
            } else if has(b"heic")
                || has(b"heix")
                || has(b"mif1")
                || has(b"msf1")
                || has(b"heim")
                || has(b"hevc")
            {
                Fmt::Heif
            } else {
                return None;
            }
        }
        _ if s(b"qoif") => Fmt::Qoi,
        _ if s(b"8BPS") => Fmt::Psd,
        _ if s(b"#?RADIANCE") || s(b"#?RGBE") => Fmt::Hdr,
        _ if s(b"BM") => Fmt::Bmp,
        _ if s(b"II*\0") || s(b"MM\0*") => Fmt::Tiff,
        _ if s(&[0, 0, 1, 0]) => Fmt::Ico,
        _ => return None,
    })
}

/// `.svg`/`.svgz` by name; otherwise text whose first KiB has an `<svg` tag. SVG has no magic
/// bytes, so the content check only runs when the name doesn't say.
fn is_svg(b: &[u8], name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    if matches!(ext.as_deref(), Some("svg" | "svgz")) {
        return true;
    }
    let head = &b[..b.len().min(1024)];
    let text = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    text.trim_ascii_start().starts_with(b"<") && head.windows(4).any(|w| w == b"<svg")
}

pub fn format_name(bytes: &[u8], name: &str) -> &'static str {
    match sniff(bytes, name) {
        Some(Fmt::Jpeg) => "JPEG",
        Some(Fmt::Png) => "PNG",
        Some(Fmt::Gif) => "GIF",
        Some(Fmt::Webp) => "WebP",
        Some(Fmt::Jxl) => "JPEG XL",
        Some(Fmt::Avif) => "AVIF",
        Some(Fmt::Heif) => "HEIF",
        Some(Fmt::Qoi) => "QOI",
        Some(Fmt::Psd) => "PSD",
        Some(Fmt::Hdr) => "Radiance HDR",
        Some(Fmt::Bmp) => "BMP",
        Some(Fmt::Tiff) => "TIFF",
        Some(Fmt::Ico) => "ICO",
        Some(Fmt::Svg) => "SVG",
        Some(Fmt::Raw) => "RAW",
        None => "unknown",
    }
}

/// Run a decoder, turning a panic into an error. Decoders parse untrusted bytes, and a panic
/// on the rayon pool would abort the whole process (and its job would never reply).
fn contain<T>(name: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(anyhow!("decoder panicked on {name}")))
}

/// Decode for display. `cancel` aborts long RAW developments. A `Want::Fast` result covers
/// the screen's device-pixel box when known, without enlarging a smaller raster.
pub fn decode(
    bytes: &[u8],
    name: &str,
    want: Want,
    cfg: &config::Config,
    cancel: Option<flashraw::CancelToken>,
    cover: Option<(u32, u32)>,
) -> Result<Decoded> {
    contain(name, || {
        decode_unguarded(bytes, name, want, cfg, cancel, cover)
    })
}

fn decode_unguarded(
    bytes: &[u8],
    name: &str,
    want: Want,
    cfg: &config::Config,
    cancel: Option<flashraw::CancelToken>,
    cover: Option<(u32, u32)>,
) -> Result<Decoded> {
    let fmt = sniff(bytes, name).ok_or_else(|| anyhow!("unrecognised image format"))?;
    let mut d = if fmt == Fmt::Raw {
        let full = want == Want::Full || cfg.raw.mode == RawMode::FullOnly;
        decode_raw(bytes, full, cfg, cancel)?
    } else if fmt == Fmt::Svg {
        let mut d = decode_svg(bytes, |w, h| match (want, cover) {
            (Want::Full, _) => SVG_FULL,
            // Just enough to cover the screen: filters (blur) cost grows with the area.
            (Want::Fast, Some((sw, sh))) => {
                let s = (sw as f32 / w).max(sh as f32 / h);
                ((w.max(h) * s).ceil() as u32).min(SVG_FULL)
            }
            (Want::Fast, None) => SVG_FAST,
        })?;
        let full = svg_width_at(&d, SVG_FULL);
        d.full_width = (full > d.width).then_some(full);
        d
    } else if let Some(d) = screen_scaled(bytes, fmt, want, cover)
        .inspect_err(|e| log::debug!("{name}: scaled decode failed, decoding in full: {e:#}"))
        .ok()
        .flatten()
    {
        finish_exif(d, bytes, true)?
    } else {
        decode_plain(bytes, fmt, false)?
    };
    d.info.file_size = bytes.len() as u64;
    limit_size(&mut d, MAX_TEXTURE, false);
    if let (Want::Fast, Some((w, h))) = (want, cover) {
        let source_width = d.width;
        if shrink_to_cover(&mut d, w, h) {
            d.full_width.get_or_insert(source_width);
        }
    }
    Ok(d)
}

/// Small preview for the gallery grid. RAW files use their embedded thumbnail/preview.
pub fn thumbnail(bytes: &[u8], name: &str, max_side: u32) -> Result<Decoded> {
    contain(name, || thumbnail_unguarded(bytes, name, max_side))
}

fn thumbnail_unguarded(bytes: &[u8], name: &str, max_side: u32) -> Result<Decoded> {
    let fmt = sniff(bytes, name).ok_or_else(|| anyhow!("unrecognised image format"))?;
    let mut d = if fmt == Fmt::Raw {
        raw_embedded(bytes, true)?
    } else if fmt == Fmt::Svg {
        decode_svg(bytes, |_, _| max_side)?
    } else if let Some(d) = reduced(bytes, fmt, max_side)
        .inspect_err(|e| log::debug!("{name}: reduced-size decode failed, decoding in full: {e:#}"))
        .ok()
        .flatten()
    {
        finish_exif(d, bytes, true)?
    } else {
        decode_plain(bytes, fmt, true)?
    };
    limit_size(&mut d, max_side, true);
    Ok(d)
}

/// Decode at about thumbnail size instead of full size, where the format allows it: JPEG by
/// scaling in the DCT (1/2 to 1/8; 24 MP: 82 -> 52 ms), WebP through libwebp's scaler (no
/// faster, but without a full-size buffer), HEIF from its embedded thumbnail (165 -> 13 ms).
/// `None` when it doesn't apply; the caller then decodes in full.
fn reduced(b: &[u8], fmt: Fmt, max_side: u32) -> Result<Option<Decoded>> {
    match fmt {
        Fmt::Jpeg => {
            use jpeg_decoder::PixelFormat;
            let mut dec = jpeg_decoder::Decoder::new(b);
            dec.read_info()?;
            let info = dec.info().ok_or_else(|| anyhow!("jpeg: no header"))?;
            if u64::from(info.width) * u64::from(info.height) > MAX_PIXELS {
                bail!("jpeg: {}x{} is too large", info.width, info.height);
            }
            let c = match info.pixel_format {
                PixelFormat::RGB24 => 3,
                PixelFormat::L8 => 1,
                _ => return Ok(None), // CMYK and 16-bit: zune-jpeg converts them
            };
            let side = max_side.min(u16::MAX.into()) as u16;
            let (w, h) = dec.scale(side, side)?;
            let px = expand(dec.decode()?, c);
            Ok(Some(rgba(w.into(), h.into(), px, "JPEG")))
        }
        #[cfg(feature = "libwebp")]
        Fmt::Webp => webp_scaled(b, |w, h| {
            let s = f64::from(max_side) / f64::from(w.max(h));
            (s < 1.).then(|| scaled_size(w, h, s, f64::round))
        }),
        #[cfg(feature = "system-libheif")]
        Fmt::Heif => {
            // Phones and cameras store a small rendition; use it when it fills a card.
            let ctx = libheif_rs::HeifContext::read_from_bytes(b)?;
            let main = ctx.primary_image_handle()?;
            let mut ids = vec![0; main.number_of_thumbnails()];
            main.thumbnail_ids(&mut ids);
            for id in ids {
                let thumb = main.thumbnail(id)?;
                if thumb.width().max(thumb.height()) >= max_side {
                    return libheif_rgba(&thumb, None).map(Some);
                }
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// The screen copy (`Want::Fast` with a screen size) decoded straight at the size that covers
/// the screen, where the decoder can scale: WebP through libwebp (no full-size buffer or
/// resize pass). `None` when it doesn't apply.
#[cfg_attr(not(feature = "libwebp"), allow(unused_variables))]
fn screen_scaled(
    b: &[u8],
    fmt: Fmt,
    want: Want,
    cover: Option<(u32, u32)>,
) -> Result<Option<Decoded>> {
    #[cfg(feature = "libwebp")]
    if let (Fmt::Webp, Want::Fast, Some((sw, sh))) = (fmt, want, cover) {
        // The oriented picture covers the screen: a quarter turn swaps the sides to cover.
        let turned = exif::Reader::new()
            .read_from_container(&mut Cursor::new(b))
            .ok()
            .and_then(|ex| {
                ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?
                    .value
                    .get_uint(0)
            })
            .is_some_and(|o| o >= 5);
        let (sw, sh) = if turned { (sh, sw) } else { (sw, sh) };
        let d = webp_scaled(b, |w, h| {
            let s = (f64::from(sw) / f64::from(w)).max(f64::from(sh) / f64::from(h));
            (s < 1.).then(|| scaled_size(w, h, s, f64::ceil))
        })?;
        return Ok(d.map(|mut d| {
            d.full_width = Some(if turned { d.info.height } else { d.info.width });
            d
        }));
    }
    Ok(None)
}

/// `w`×`h` times `s`, rounded by `round`, at least 1×1.
#[cfg(feature = "libwebp")]
fn scaled_size(w: u32, h: u32, s: f64, round: fn(f64) -> f64) -> (u32, u32) {
    let side = |v: u32| (round(f64::from(v) * s) as u32).max(1);
    (side(w), side(h))
}

/// A still WebP decoded by libwebp's scaler straight to the size `fit` picks from the source
/// size (`None`: no scaling wanted). Orientation is not applied; the info keeps the source size.
#[cfg(feature = "libwebp")]
fn webp_scaled(
    b: &[u8],
    fit: impl FnOnce(u32, u32) -> Option<(u32, u32)>,
) -> Result<Option<Decoded>> {
    let dec = image_webp::WebPDecoder::new(Cursor::new(b))?;
    let (w, h) = dec.dimensions();
    let Some((tw, th)) = (!dec.is_animated()).then(|| fit(w, h)).flatten() else {
        return Ok(None);
    };
    let px = libwebp_rgba(b, tw, th, true).ok_or_else(|| anyhow!("libwebp: decode failed"))?;
    let mut d = rgba(tw, th, px, "WebP");
    (d.info.width, d.info.height) = (w, h);
    Ok(Some(d))
}

fn rgba(width: u32, height: u32, rgba: Vec<u8>, format: &'static str) -> Decoded {
    Decoded {
        width,
        height,
        pixels: rgba,
        delay_ms: 0,
        more: Vec::new(),
        info: ImageInfo {
            format,
            width,
            height,
            color_space: "sRGB".into(),
            ..Default::default()
        },
        stage: Stage::Final,
        full_width: None,
    }
}

fn decode_plain(b: &[u8], fmt: Fmt, first_frame_only: bool) -> Result<Decoded> {
    use zune_core::bytestream::ZCursor;
    use zune_core::colorspace::ColorSpace as ZCs;
    use zune_core::options::DecoderOptions;

    let mut apply_exif_orientation = true;
    let d = match fmt {
        Fmt::Jpeg => {
            // zune-jpeg refuses sides over 16384 by default; JPEG allows 65535 and
            // `limit_size` downscales, so only the total pixel count is capped.
            let opts = DecoderOptions::new_fast()
                .jpeg_set_out_colorspace(ZCs::RGBA)
                .set_max_width(usize::from(u16::MAX))
                .set_max_height(usize::from(u16::MAX));
            let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(b), opts);
            dec.decode_headers()?;
            let (w, h) = dec
                .dimensions()
                .ok_or_else(|| anyhow!("jpeg: no dimensions"))?;
            if w as u64 * h as u64 > MAX_PIXELS {
                bail!("jpeg: {w}x{h} is too large");
            }
            let px = dec.decode()?;
            let (w, h) = dec
                .dimensions()
                .ok_or_else(|| anyhow!("jpeg: no dimensions"))?;
            rgba(w as u32, h as u32, px, "JPEG")
        }
        Fmt::Gif => {
            use image::AnimationDecoder;
            let dec = image::codecs::gif::GifDecoder::new(Cursor::new(b))?;
            collect_anim(dec.into_frames(), "GIF", first_frame_only)?
        }
        Fmt::Png => {
            let mut dec = png::Decoder::new(Cursor::new(b));
            // No ALPHA transform: png adds alpha row by row on one thread; `expand` does it
            // in parallel.
            dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
            let mut r = dec.read_info()?;
            if r.info().animation_control().is_some() {
                use image::AnimationDecoder;
                drop(r);
                let dec = image::codecs::png::PngDecoder::new(Cursor::new(b))?.apng()?;
                return collect_anim(dec.into_frames(), "APNG", first_frame_only);
            }
            let mut buf = vec![
                0;
                r.output_buffer_size()
                    .ok_or_else(|| anyhow!("png too large"))?
            ];
            let fi = r.next_frame(&mut buf)?;
            buf.truncate(fi.buffer_size());
            let px = expand(buf, fi.color_type.samples());
            rgba(fi.width, fi.height, px, "PNG")
        }
        Fmt::Webp => {
            let mut dec = image_webp::WebPDecoder::new(Cursor::new(b))?;
            let (w, h) = dec.dimensions();
            if dec.is_animated() {
                let size = dec
                    .output_buffer_size()
                    .ok_or_else(|| anyhow!("webp too large"))?;
                let c = if dec.has_alpha() { 4 } else { 3 };
                let n = if first_frame_only {
                    1
                } else {
                    (dec.num_frames() as usize)
                        .min((MAX_ANIM_BYTES / (w as usize * h as usize * 4).max(1)).max(1))
                };
                let mut frames = Vec::with_capacity(n);
                for _ in 0..n {
                    let mut buf = vec![0; size];
                    let delay = dec.read_frame(&mut buf)?;
                    frames.push((expand(buf, c), delay));
                }
                return Decoded::animated(w, h, frames, "WebP");
            }
            #[cfg(feature = "libwebp")]
            if let Some(px) = libwebp_rgba(b, w, h, false) {
                return finish_exif(rgba(w, h, px, "WebP"), b, true);
            }
            let mut buf = vec![
                0;
                dec.output_buffer_size()
                    .ok_or_else(|| anyhow!("webp too large"))?
            ];
            dec.read_image(&mut buf)?;
            let px = expand(buf, if dec.has_alpha() { 4 } else { 3 });
            rgba(w, h, px, "WebP")
        }
        Fmt::Jxl => {
            apply_exif_orientation = false; // both decoders render oriented output
            #[cfg(feature = "libjxl")]
            match libjxl::decode(b) {
                Ok((w, h, px)) => return finish_exif(rgba(w, h, px, "JPEG XL"), b, false),
                Err(e) => log::debug!("libjxl failed, trying jxl-oxide: {e}"),
            }
            let img = jxl_oxide::JxlImage::builder()
                .read(Cursor::new(b))
                .map_err(|e| anyhow!("jxl: {e}"))?;
            let render = img.render_frame(0).map_err(|e| anyhow!("jxl: {e}"))?;
            let (w, h) = (img.width(), img.height());
            match jxl_rgba(&render, w, h) {
                Some(px) => rgba(w, h, px, "JPEG XL"),
                None => {
                    let mut stream = render.stream();
                    let (w, h, c) = (stream.width(), stream.height(), stream.channels() as usize);
                    let mut buf = vec![0u8; w as usize * h as usize * c];
                    stream.write_to_buffer(&mut buf);
                    rgba(w, h, expand(buf, c), "JPEG XL")
                }
            }
        }
        Fmt::Avif => {
            #[cfg(feature = "libavif")]
            match libavif::decode(b) {
                Ok((w, h, px)) => return finish_exif(rgba(w, h, px, "AVIF"), b, true),
                Err(e) => log::debug!("libavif failed, trying avif-decode: {e}"),
            }
            let img = avif_decode::Decoder::from_avif(b)?.to_image()?;
            // 8-bit by truncating 16-bit samples, as before; rows convert in parallel.
            let (w, h, px) = match img {
                avif_decode::Image::Rgba8(i) => {
                    par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
                        [p.r, p.g, p.b, p.a]
                    })
                }
                avif_decode::Image::Rgb8(i) => {
                    par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
                        [p.r, p.g, p.b, 255]
                    })
                }
                avif_decode::Image::Rgba16(i) => {
                    par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
                        [
                            (p.r >> 8) as u8,
                            (p.g >> 8) as u8,
                            (p.b >> 8) as u8,
                            (p.a >> 8) as u8,
                        ]
                    })
                }
                avif_decode::Image::Rgb16(i) => {
                    par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
                        [(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8, 255]
                    })
                }
                avif_decode::Image::Gray8(i) => {
                    par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
                        let v = p.value();
                        [v, v, v, 255]
                    })
                }
                avif_decode::Image::Gray16(i) => {
                    par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
                        let v = (p.value() >> 8) as u8;
                        [v, v, v, 255]
                    })
                }
            };
            rgba(w as u32, h as u32, px, "AVIF")
        }
        Fmt::Heif => {
            apply_exif_orientation = false; // irot/imir are applied by the decoder
            decode_heif(b)?
        }
        Fmt::Qoi => {
            let mut dec = zune_qoi::QoiDecoder::new(ZCursor::new(b));
            let px = dec.decode()?;
            let (w, h) = dec
                .dimensions()
                .ok_or_else(|| anyhow!("qoi: no dimensions"))?;
            let c = dec.colorspace().map_or(4, |c| c.num_components());
            rgba(w as u32, h as u32, expand(px, c), "QOI")
        }
        Fmt::Psd => {
            let mut dec = zune_psd::PSDDecoder::new(ZCursor::new(b));
            let res = dec.decode().map_err(|e| anyhow!("psd: {e:?}"))?;
            let (w, h) = dec
                .dimensions()
                .ok_or_else(|| anyhow!("psd: no dimensions"))?;
            let c = dec.colorspace().map_or(3, |c| c.num_components());
            let px = match res {
                zune_core::result::DecodingResult::U8(v) => v,
                zune_core::result::DecodingResult::U16(v) => {
                    v.iter().map(|&x| (x >> 8) as u8).collect()
                }
                zune_core::result::DecodingResult::F32(v) => v
                    .iter()
                    .map(|&x| (x.clamp(0.0, 1.0) * 255.0) as u8)
                    .collect(),
                _ => bail!("psd: unsupported sample type"),
            };
            rgba(w as u32, h as u32, expand(px, c), "PSD")
        }
        Fmt::Hdr => {
            let mut dec = zune_hdr::HdrDecoder::new(ZCursor::new(b));
            let px = dec.decode()?;
            let (w, h) = dec
                .dimensions()
                .ok_or_else(|| anyhow!("hdr: no dimensions"))?;
            // Reinhard tone map + sRGB-ish gamma for display.
            let px: Vec<u8> = px
                .iter()
                .map(|&v| ((v / (1.0 + v)).max(0.0).powf(1.0 / 2.2) * 255.0) as u8)
                .collect();
            rgba(w as u32, h as u32, expand(px, 3), "Radiance HDR")
        }
        Fmt::Bmp | Fmt::Tiff | Fmt::Ico => {
            let img = image::load_from_memory(b)?.into_rgba8();
            let (w, h) = img.dimensions();
            rgba(w, h, img.into_raw(), format_name(b, ""))
        }
        Fmt::Raw | Fmt::Svg => unreachable!("decoded before decode_plain"),
    };
    finish_exif(d, b, apply_exif_orientation)
}

/// Fill EXIF info and, unless the decoder already oriented the pixels, apply its orientation.
fn finish_exif(mut d: Decoded, b: &[u8], apply_orientation: bool) -> Result<Decoded> {
    if let Ok(ex) = exif::Reader::new().read_from_container(&mut Cursor::new(b)) {
        let o = fill_exif(&mut d.info, &ex);
        if apply_orientation && o > 1 {
            orient_in_place(&mut d, o);
        }
    }
    Ok(d)
}

/// Longer side of an SVG rendered before the screen size is known (the first image).
const SVG_FAST: u32 = 2048;
/// Longer side of the `Want::Full` render that zooming past the screen copy asks for. Blur
/// filters make large renders slow (seconds for some icons at 4096), so it stays modest.
/// shortcut: zooming beyond `SVG_FULL` magnifies pixels; re-render the visible region instead
/// if deep zoom into vector art becomes a use case.
const SVG_FULL: u32 = 4096;

/// Width of a render of `d`'s document whose longer side is `side`.
fn svg_width_at(d: &Decoded, side: u32) -> u32 {
    ((d.width as f32 * side as f32 / d.width.max(d.height) as f32).round() as u32).max(1)
}

/// Render an SVG (or gzipped SVGZ) so its longer side is `side(doc_w, doc_h)` px, whatever its
/// own size. The info panel reports the document's own size. Text uses the system fonts.
fn decode_svg(b: &[u8], side: impl FnOnce(f32, f32) -> u32) -> Result<Decoded> {
    use resvg::{tiny_skia, usvg};
    static FONTS: std::sync::OnceLock<std::sync::Arc<usvg::fontdb::Database>> =
        std::sync::OnceLock::new();
    let fontdb = FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            std::sync::Arc::new(db)
        })
        .clone(); // Arc: shared by every SVG
    let opt = usvg::Options {
        fontdb,
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(b, &opt).map_err(|e| anyhow!("svg: {e}"))?;
    let size = tree.size();
    let scale = side(size.width(), size.height()) as f32 / size.width().max(size.height());
    let (w, h) = (
        ((size.width() * scale).round() as u32).max(1),
        ((size.height() * scale).round() as u32).max(1),
    );
    let mut pixmap =
        tiny_skia::Pixmap::new(w, h).ok_or_else(|| anyhow!("svg: can't render {w}x{h}"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut px = pixmap.take();
    // tiny-skia renders premultiplied alpha; textures are straight.
    px.par_chunks_mut(4 * 4096).for_each(|c| {
        for p in c.as_chunks_mut::<4>().0 {
            let a = u16::from(p[3]);
            if a != 0 && a != 255 {
                for v in &mut p[..3] {
                    *v = ((u16::from(*v) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
    });
    let mut d = rgba(w, h, px, "SVG");
    (d.info.width, d.info.height) = (size.width().round() as u32, size.height().round() as u32);
    Ok(d)
}

fn collect_anim(
    frames: image::Frames<'_>,
    format: &'static str,
    first_frame_only: bool,
) -> Result<Decoded> {
    let mut out = Vec::new();
    let (mut w, mut h, mut bytes) = (0, 0, 0usize);
    for f in frames {
        let f = f?;
        let (n, d) = f.delay().numer_denom_ms();
        let buf = f.into_buffer();
        (w, h) = buf.dimensions();
        bytes += buf.len();
        out.push((buf.into_raw(), n / d.max(1)));
        // Gallery never shows later frames. Otherwise stop at the animation memory cap.
        if first_frame_only || bytes > MAX_ANIM_BYTES {
            break;
        }
    }
    Decoded::animated(w, h, out, format)
}

fn decode_heif(b: &[u8]) -> Result<Decoded> {
    // With system libheif built in, it takes large single-picture files: libde265 decodes
    // their wavefront rows in parallel (24 MP: 608 -> 142 ms). heic-rs takes grids (phone
    // photos), where its parallel tile decode is 2-5x faster, small pictures (libheif's thread
    // start-up costs more than they take), and anything libheif fails on.
    #[cfg(feature = "system-libheif")]
    if heic_rs::probe(b)
        .is_ok_and(|i| !i.is_grid && u64::from(i.width) * u64::from(i.height) >= 1 << 20)
    {
        match decode_libheif(b) {
            Ok(d) => return Ok(d),
            Err(e) => log::debug!("libheif failed, trying heic-rs: {e:#}"),
        }
    }
    use heic_rs::{DecodeOptions, PixelLayout};
    // heic-rs rounds 10-bit sources to 8 bits in its fixed-point color conversion (within
    // 1 LSB of float). A 16-bit decode rounded here gave the same pixels 40% slower.
    let img = heic_rs::decode(
        b,
        &DecodeOptions::default()
            .with_layout(PixelLayout::Rgba8)
            .with_alpha(true),
    )
    .map_err(|e| anyhow!("heif: {e}"))?;
    Ok(rgba(img.width, img.height, img.data, "HEIF"))
}

#[cfg(feature = "system-libheif")]
fn decode_libheif(b: &[u8]) -> Result<Decoded> {
    use libheif_rs::{DecodingOptions, HeifContext};
    let ctx = HeifContext::read_from_bytes(b)?;
    let handle = ctx.primary_image_handle()?;
    let mut opts = DecodingOptions::new().ok_or_else(|| anyhow!("heif: no decoding options"))?;
    // libheif's default is one codec thread; libde265 needs more to decode WPP rows in parallel.
    opts.set_num_codec_threads(std::thread::available_parallelism().map_or(1, |n| n.get() as u32));
    libheif_rgba(&handle, Some(opts))
}

/// Decode one libheif image (with its irot/imir applied) to RGBA.
#[cfg(feature = "system-libheif")]
fn libheif_rgba(
    handle: &libheif_rs::ImageHandle,
    opts: Option<libheif_rs::DecodingOptions>,
) -> Result<Decoded> {
    use libheif_rs::{ColorSpace, LibHeif, RgbChroma};
    let img = LibHeif::new().decode(handle, ColorSpace::Rgb(RgbChroma::Rgba), opts)?;
    let plane = img
        .planes()
        .interleaved
        .ok_or_else(|| anyhow!("heif: no interleaved plane"))?;
    let (w, h) = (plane.width, plane.height);
    let mut px = Vec::with_capacity(w as usize * h as usize * 4);
    for row in plane.data.chunks(plane.stride).take(h as usize) {
        px.extend_from_slice(&row[..w as usize * 4]);
    }
    Ok(rgba(w, h, px, "HEIF"))
}

fn decode_raw(
    b: &[u8],
    full: bool,
    cfg: &config::Config,
    cancel: Option<flashraw::CancelToken>,
) -> Result<Decoded> {
    if !full {
        return raw_embedded(b, false);
    }
    use flashraw::{ColorSpace, DecodeOptions, OutputFormat, WhiteBalanceMode};
    let raw = flashraw::FlashRaw::open(b)?;
    let mut opts =
        DecodeOptions::new(OutputFormat::Rgba8).with_color_space(match cfg.raw.color_space {
            config::ColorSpace::Srgb => ColorSpace::Srgb,
            config::ColorSpace::DisplayP3 => ColorSpace::DisplayP3,
        });
    opts.white_balance = match cfg.raw.white_balance {
        config::WhiteBalance::Camera => WhiteBalanceMode::AsShot,
        config::WhiteBalance::Auto => WhiteBalanceMode::Auto,
        config::WhiteBalance::Daylight => WhiteBalanceMode::Daylight,
    };
    opts.preview_fallback = true;
    opts.cancel = cancel;
    let frame = raw.decode(opts)?;
    let px = frame
        .as_u8()
        .ok_or_else(|| anyhow!("raw: no 8-bit output"))?;
    let px = expand(px.to_vec(), frame.cpp as usize);
    let mut d = rgba(frame.width, frame.height, px, "RAW");
    d.stage = Stage::RawFull;
    d.info.color_space = match cfg.raw.color_space {
        config::ColorSpace::Srgb => "sRGB",
        config::ColorSpace::DisplayP3 => "Display P3",
    }
    .into();
    raw_info(&raw, &mut d.info);
    Ok(d)
}

/// Stage 1: the largest (or, for thumbnails, smallest usable) embedded preview, no sensor decode.
fn raw_embedded(b: &[u8], small: bool) -> Result<Decoded> {
    let raw = flashraw::FlashRaw::open(b)?;
    let pick = if small {
        // The tiny EXIF thumbnail is often 160px; prefer one big enough for a grid cell.
        raw.previews()
            .iter()
            .filter(|p| p.width >= 256 || p.width == 0)
            .min_by_key(|p| p.width)
            .or(raw.preview())
    } else {
        raw.preview()
    };
    let mut d = match pick {
        Some(p) if p.encoding == flashraw::PreviewEncoding::Jpeg => {
            use zune_core::{
                bytestream::ZCursor, colorspace::ColorSpace as ZCs, options::DecoderOptions,
            };
            let jpg = raw.preview_bytes(p)?;
            let mut dec = zune_jpeg::JpegDecoder::new_with_options(
                ZCursor::new(jpg),
                DecoderOptions::new_fast().jpeg_set_out_colorspace(ZCs::RGBA),
            );
            let px = dec.decode()?;
            let (w, h) = dec
                .dimensions()
                .ok_or_else(|| anyhow!("raw preview: no dimensions"))?;
            let mut d = rgba(w as u32, h as u32, px, "RAW");
            orient_in_place(&mut d, p.orientation as u32);
            d
        }
        Some(p) => {
            let img = raw.decode_preview_rgb(p)?;
            let mut d = rgba(img.width, img.height, expand(img.rgb, 3), "RAW");
            orient_in_place(&mut d, p.orientation as u32);
            d
        }
        None => {
            // No embedded preview: a fast half-size demosaic.
            let mut o = flashraw::DecodeOptions::new(flashraw::OutputFormat::Rgba8);
            o.demosaic = flashraw::Demosaic::HalfSize;
            let f = raw.decode(o)?;
            let px = f
                .as_u8()
                .ok_or_else(|| anyhow!("raw: no 8-bit output"))?
                .to_vec();
            rgba(f.width, f.height, expand(px, f.cpp as usize), "RAW")
        }
    };
    d.stage = Stage::RawPreview;
    raw_info(&raw, &mut d.info);
    Ok(d)
}

fn raw_info(raw: &flashraw::FlashRaw, info: &mut ImageInfo) {
    let m = raw.metadata();
    info.format = "RAW";
    if m.width > 0 {
        (info.width, info.height) = (m.width, m.height);
    }
    if let Some(ex) = raw
        .exif_bytes()
        .and_then(|e| exif::Reader::new().read_raw(e.to_vec()).ok())
    {
        fill_exif(info, &ex);
    }
    if !info.exif.iter().any(|(k, _)| *k == "Camera") {
        let cam = format!("{} {}", m.make, m.model).trim().to_string();
        if !cam.is_empty() {
            info.exif.insert(0, ("Camera", cam));
        }
    }
}

/// Fill HUD fields; returns the EXIF orientation (1 when absent).
fn fill_exif(info: &mut ImageInfo, ex: &exif::Exif) -> u32 {
    use exif::{In, Tag, Value};
    let get = |t: Tag| {
        let f = ex.get_field(t, In::PRIMARY)?;
        let text;
        let f = match &f.value {
            // Cameras pad text with NULs, which the reader splits into empty strings
            // (a manual lens: nothing but padding). Keep the first real string.
            Value::Ascii(parts) if parts.len() > 1 => {
                let part = parts
                    .iter()
                    .find(|p| p.iter().any(|c| !c.is_ascii_whitespace()))?;
                text = exif::Field {
                    tag: f.tag,
                    ifd_num: f.ifd_num,
                    value: Value::Ascii(vec![part.clone()]), // one short string
                };
                &text
            }
            // 0/0 or 0 means unknown (aperture and focal length of a manual lens).
            Value::Rational(r) if r.first().is_none_or(|r| r.num == 0 || r.denom == 0) => {
                return None;
            }
            _ => f,
        };
        Some(
            f.display_value()
                .with_unit(ex)
                .to_string()
                .trim_matches('"')
                .trim()
                .to_string(),
        )
    };
    let make = get(Tag::Make).unwrap_or_default();
    let model = get(Tag::Model).unwrap_or_default();
    let camera = if model.starts_with(&make) {
        model
    } else {
        format!("{make} {model}")
    };
    let mut push = |k: &'static str, v: Option<String>| {
        // Sony writes "----" for an unknown lens.
        if let Some(v) = v.filter(|v| !v.is_empty() && v.chars().any(|c| c != '-')) {
            info.exif.push((k, v));
        }
    };
    push("Camera", Some(camera.trim().to_string()));
    push("Lens", get(Tag::LensModel));
    push("Shutter", get(Tag::ExposureTime));
    push("Aperture", get(Tag::FNumber));
    push("ISO", get(Tag::PhotographicSensitivity));
    push("Focal length", get(Tag::FocalLength));
    push("Taken", get(Tag::DateTimeOriginal));
    if let Some(cs) = ex
        .get_field(Tag::ColorSpace, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
    {
        info.color_space = if cs == 1 {
            "sRGB".into()
        } else {
            "Uncalibrated / Adobe RGB".into()
        };
    }
    ex.get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1)
}

/// Still WebP through libwebp into an RGBA buffer we own. `use_threads` runs the loop filter
/// on a second thread (24 MP: 107 -> 70 ms). `None` lets image-webp try.
#[cfg(feature = "libwebp")]
/// Decode into `w`×`h` RGBA; `scaled` resizes to that instead of requiring the image's size.
fn libwebp_rgba(b: &[u8], w: u32, h: u32, scaled: bool) -> Option<Vec<u8>> {
    use libwebp_sys::{VP8StatusCode, WEBP_CSP_MODE, WebPDecode, WebPDecoderConfig};
    let stride = w as usize * 4;
    let mut out = vec![0u8; stride * h as usize];
    let mut cfg = WebPDecoderConfig::new().ok()?;
    cfg.options.use_threads = 1;
    if scaled {
        cfg.options.use_scaling = 1;
        (cfg.options.scaled_width, cfg.options.scaled_height) = (w as i32, h as i32);
    }
    cfg.output.colorspace = WEBP_CSP_MODE::MODE_RGBA;
    cfg.output.is_external_memory = 1;
    cfg.output.u.RGBA.rgba = out.as_mut_ptr();
    cfg.output.u.RGBA.stride = stride as i32;
    cfg.output.u.RGBA.size = out.len();
    // SAFETY: `b` is readable for `b.len()` bytes; with external memory libwebp writes only
    // inside `out` (`size`, rows `stride` apart) and fails if the image doesn't fit. Nothing is
    // allocated on libwebp's side, so there is no WebPFreeDecBuffer to call.
    let st = unsafe { WebPDecode(b.as_ptr(), b.len(), &mut cfg) };
    (st == VP8StatusCode::VP8_STATUS_OK).then_some(out)
}

/// Gray, gray+alpha or RGB samples -> RGBA, in parallel blocks.
fn expand(px: Vec<u8>, channels: usize) -> Vec<u8> {
    fn go<const C: usize>(px: &[u8], f: impl Fn(&[u8; C]) -> [u8; 4] + Sync) -> Vec<u8> {
        const BLOCK: usize = 16 * 1024;
        let src = px.as_chunks::<C>().0;
        let mut out = vec![0u8; src.len() * 4];
        out.par_chunks_mut(BLOCK * 4)
            .zip(src.par_chunks(BLOCK))
            .for_each(|(o, s)| {
                for (o, s) in o.as_chunks_mut::<4>().0.iter_mut().zip(s) {
                    *o = f(s);
                }
            });
        out
    }
    match channels {
        4 => px,
        3 => go::<3>(&px, |p| [p[0], p[1], p[2], 255]),
        2 => go::<2>(&px, |p| [p[0], p[0], p[0], p[1]]),
        _ => go::<1>(&px, |p| [p[0], p[0], p[0], 255]),
    }
}

/// A strided decoder image -> tightly packed RGBA8, rows in parallel.
fn par_rgba<P: Sync>(
    w: usize,
    h: usize,
    stride: usize,
    buf: &[P],
    f: impl Fn(&P) -> [u8; 4] + Sync,
) -> (usize, usize, Vec<u8>) {
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let src = &buf[y * stride..y * stride + w];
        for (o, p) in row.as_chunks_mut::<4>().0.iter_mut().zip(src) {
            *o = f(p);
        }
    });
    (w, h, out)
}

/// libjxl (the `djxl` decoder) through a hand-written FFI subset of `<jxl/decode.h>` and
/// `<jxl/thread_parallel_runner.h>`, linked against the system library.
/// (`jpegxl-sys` is GPL-3.0; libjxl itself is BSD-3-Clause.)
#[cfg(feature = "libjxl")]
mod libjxl {
    use anyhow::{Result, anyhow, bail};
    use std::ffi::{c_int, c_void};

    #[repr(C)]
    pub(super) struct PixelFormat {
        num_channels: u32,
        data_type: c_int,
        endianness: c_int,
        align: usize,
    }
    #[repr(C)]
    pub(super) struct ColorEncoding {
        color_space: c_int,
        white_point: c_int,
        white_point_xy: [f64; 2],
        primaries: c_int,
        primaries_red_xy: [f64; 2],
        primaries_green_xy: [f64; 2],
        primaries_blue_xy: [f64; 2],
        transfer_function: c_int,
        gamma: f64,
        rendering_intent: c_int,
    }
    /// `JxlBasicInfo`; only the leading fields are read, the rest is sized padding.
    #[repr(C)]
    pub(super) struct BasicInfo {
        have_container: c_int,
        xsize: u32,
        ysize: u32,
        _bits: [u32; 2],
        _intensity: [f32; 2],
        _relative: c_int,
        _linear_below: f32,
        _uses_original_profile: c_int,
        _have_preview: c_int,
        _have_animation: c_int,
        orientation: c_int,
        num_color_channels: u32,
        _rest: [u32; 4 + 2 + 4 + 2],
        _padding: [u8; 100],
    }

    const SUCCESS: c_int = 0;
    const NEED_MORE_INPUT: c_int = 2;
    const NEED_IMAGE_OUT_BUFFER: c_int = 5;
    const BASIC_INFO: c_int = 0x40;
    const COLOR_ENCODING: c_int = 0x100;
    const FULL_IMAGE: c_int = 0x1000;

    #[link(name = "jxl")]
    unsafe extern "C" {
        fn JxlDecoderCreate(mm: *const c_void) -> *mut c_void;
        fn JxlDecoderDestroy(dec: *mut c_void);
        fn JxlDecoderSetParallelRunner(
            dec: *mut c_void,
            runner: *const c_void,
            opaque: *mut c_void,
        ) -> c_int;
        fn JxlDecoderSubscribeEvents(dec: *mut c_void, events: c_int) -> c_int;
        fn JxlDecoderSetInput(dec: *mut c_void, data: *const u8, size: usize) -> c_int;
        fn JxlDecoderCloseInput(dec: *mut c_void);
        fn JxlDecoderProcessInput(dec: *mut c_void) -> c_int;
        fn JxlDecoderGetBasicInfo(dec: *const c_void, info: *mut BasicInfo) -> c_int;
        fn JxlDecoderSetPreferredColorProfile(dec: *mut c_void, ce: *const ColorEncoding) -> c_int;
        fn JxlDecoderImageOutBufferSize(
            dec: *const c_void,
            f: *const PixelFormat,
            size: *mut usize,
        ) -> c_int;
        fn JxlDecoderSetImageOutBuffer(
            dec: *mut c_void,
            f: *const PixelFormat,
            buf: *mut u8,
            size: usize,
        ) -> c_int;
    }
    #[link(name = "jxl_threads")]
    unsafe extern "C" {
        fn JxlThreadParallelRunner(
            opaque: *mut c_void,
            jpar: *mut c_void,
            init: *const c_void,
            func: *const c_void,
            start: u32,
            end: u32,
        ) -> c_int;
        fn JxlThreadParallelRunnerCreate(mm: *const c_void, n: usize) -> *mut c_void;
        fn JxlThreadParallelRunnerDestroy(runner: *mut c_void);
        fn JxlThreadParallelRunnerDefaultNumWorkerThreads() -> usize;
    }

    /// Owns the decoder and runner so every exit path frees them.
    struct Handles(*mut c_void, *mut c_void);
    impl Drop for Handles {
        fn drop(&mut self) {
            // SAFETY: both pointers came from their Create calls (or are null) and are freed once.
            unsafe {
                if !self.0.is_null() {
                    JxlDecoderDestroy(self.0);
                }
                if !self.1.is_null() {
                    JxlThreadParallelRunnerDestroy(self.1);
                }
            }
        }
    }

    /// First displayed frame as straight RGBA8, oriented, XYB converted to sRGB (as `djxl`).
    pub fn decode(b: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        // SAFETY: the decoder reads `b`, which outlives it; `out` is (re)allocated to exactly the
        // size libjxl asks for and is not touched by Rust between SetImageOutBuffer and FULL_IMAGE.
        unsafe {
            let h = Handles(
                JxlDecoderCreate(std::ptr::null()),
                JxlThreadParallelRunnerCreate(
                    std::ptr::null(),
                    JxlThreadParallelRunnerDefaultNumWorkerThreads(),
                ),
            );
            if h.0.is_null() || h.1.is_null() {
                bail!("libjxl: out of memory");
            }
            let dec = h.0;
            let fmt = PixelFormat {
                num_channels: 4,
                data_type: 2, /* UINT8 */
                endianness: 0,
                align: 0,
            };
            let mut info: BasicInfo = std::mem::zeroed();
            let mut out: Vec<u8> = Vec::new();
            if JxlDecoderSetParallelRunner(dec, JxlThreadParallelRunner as *const c_void, h.1)
                != SUCCESS
                || JxlDecoderSubscribeEvents(dec, BASIC_INFO | COLOR_ENCODING | FULL_IMAGE)
                    != SUCCESS
                || JxlDecoderSetInput(dec, b.as_ptr(), b.len()) != SUCCESS
            {
                bail!("libjxl: setup failed");
            }
            JxlDecoderCloseInput(dec);
            loop {
                match JxlDecoderProcessInput(dec) {
                    BASIC_INFO => {
                        if JxlDecoderGetBasicInfo(dec, &mut info) != SUCCESS {
                            bail!("libjxl: no basic info");
                        }
                        let px = u64::from(info.xsize) * u64::from(info.ysize);
                        if px == 0 || px > super::MAX_PIXELS {
                            bail!("libjxl: {}x{} out of range", info.xsize, info.ysize);
                        }
                    }
                    COLOR_ENCODING => {
                        // Only honoured for XYB (lossy) images; others keep their own encoding.
                        let srgb = ColorEncoding {
                            color_space: if info.num_color_channels == 1 { 1 } else { 0 },
                            white_point: 1, // D65
                            white_point_xy: [0.; 2],
                            primaries: 1, // sRGB
                            primaries_red_xy: [0.; 2],
                            primaries_green_xy: [0.; 2],
                            primaries_blue_xy: [0.; 2],
                            transfer_function: 13, // sRGB
                            gamma: 0.,
                            rendering_intent: 1, // relative
                        };
                        JxlDecoderSetPreferredColorProfile(dec, &srgb);
                    }
                    NEED_IMAGE_OUT_BUFFER => {
                        let mut size = 0;
                        if JxlDecoderImageOutBufferSize(dec, &fmt, &mut size) != SUCCESS {
                            bail!("libjxl: no buffer size");
                        }
                        out = vec![0; size];
                        if JxlDecoderSetImageOutBuffer(dec, &fmt, out.as_mut_ptr(), size) != SUCCESS
                        {
                            bail!("libjxl: buffer rejected");
                        }
                    }
                    FULL_IMAGE => {
                        // Orientations 5..=8 transpose; xsize/ysize are pre-orientation.
                        let (w, h) = if info.orientation >= 5 {
                            (info.ysize, info.xsize)
                        } else {
                            (info.xsize, info.ysize)
                        };
                        return Ok((w, h, out));
                    }
                    NEED_MORE_INPUT => return Err(anyhow!("libjxl: truncated file")),
                    s => bail!("libjxl: decode error (status {s})"),
                }
            }
        }
    }
}

/// AVIF through the system libavif (dav1d), via a hand-written FFI subset of `<avif/avif.h>`.
/// Untiled 24 MP: ~90 ms against ~125 ms for avif-decode (rav1d + single-threaded YUV->RGB).
#[cfg(feature = "libavif")]
mod libavif {
    use anyhow::{Result, bail};
    use std::ffi::{c_int, c_void};

    /// `avifRGBImage` (libavif 1.x, soname 16).
    #[repr(C)]
    pub(super) struct RgbImage {
        width: u32,
        height: u32,
        depth: u32,
        format: c_int,
        _chroma: [c_int; 2],
        _flags: [c_int; 4],
        max_threads: c_int,
        pixels: *mut u8,
        row_bytes: u32,
    }

    const RESULT_OK: c_int = 0;
    const RGB_FORMAT_RGBA: c_int = 1;

    #[link(name = "avif")]
    unsafe extern "C" {
        fn avifDecoderCreate() -> *mut c_void;
        fn avifDecoderDestroy(dec: *mut c_void);
        fn avifImageCreateEmpty() -> *mut c_void;
        fn avifImageDestroy(img: *mut c_void);
        fn avifDecoderReadMemory(
            dec: *mut c_void,
            img: *mut c_void,
            data: *const u8,
            size: usize,
        ) -> c_int;
        fn avifRGBImageSetDefaults(rgb: *mut RgbImage, img: *const c_void);
        fn avifImageYUVToRGB(img: *const c_void, rgb: *mut RgbImage) -> c_int;
    }

    /// Owns the decoder and image so every exit path frees them.
    struct Handles(*mut c_void, *mut c_void);
    impl Drop for Handles {
        fn drop(&mut self) {
            // SAFETY: both pointers came from their Create calls (or are null) and are freed once.
            unsafe {
                if !self.0.is_null() {
                    avifDecoderDestroy(self.0);
                }
                if !self.1.is_null() {
                    avifImageDestroy(self.1);
                }
            }
        }
    }

    /// Primary image as straight RGBA8 (higher depths rounded down by libavif).
    pub fn decode(b: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        // SAFETY: `avifDecoder` starts with `codecChoice` then `int maxThreads` (offset 4) in
        // every libavif 1.x; `b` outlives the decoder; `out` holds `row_bytes * height` bytes.
        unsafe {
            let h = Handles(avifDecoderCreate(), avifImageCreateEmpty());
            if h.0.is_null() || h.1.is_null() {
                bail!("libavif: out of memory");
            }
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
            *(h.0 as *mut c_int).add(1) = threads as c_int;
            let t = std::time::Instant::now();
            let r = avifDecoderReadMemory(h.0, h.1, b.as_ptr(), b.len());
            let t_read = t.elapsed();
            if r != RESULT_OK {
                bail!("libavif: read failed ({r})");
            }
            let mut rgb: RgbImage = std::mem::zeroed();
            avifRGBImageSetDefaults(&mut rgb, h.1);
            let (w, ht) = (rgb.width, rgb.height);
            if u64::from(w) * u64::from(ht) == 0 || u64::from(w) * u64::from(ht) > super::MAX_PIXELS
            {
                bail!("libavif: {w}x{ht} out of range");
            }
            rgb.depth = 8;
            rgb.format = RGB_FORMAT_RGBA;
            rgb.max_threads = threads as c_int;
            let mut out = vec![0u8; w as usize * ht as usize * 4];
            rgb.pixels = out.as_mut_ptr();
            rgb.row_bytes = w * 4;
            let r = avifImageYUVToRGB(h.1, &mut rgb);
            if r != RESULT_OK {
                bail!("libavif: YUV to RGB failed ({r})");
            }
            log::debug!(
                "libavif {w}x{ht}: decode {} ms, to RGBA {} ms",
                t_read.as_millis(),
                (t.elapsed() - t_read).as_millis()
            );
            Ok((w, ht, out))
        }
    }
}

/// JXL render -> RGBA8 in parallel rows. jxl-oxide's `ImageStream` converts one sample at a
/// time on one thread (~250 ms for 24 MP). Covers the common case: no orientation, gray or
/// RGB float planes the size of the image, optional float alpha, no black channel. `None`
/// means "use the stream".
fn jxl_rgba(render: &jxl_oxide::Render, w: u32, h: u32) -> Option<Vec<u8>> {
    use jxl_render::ImageBuffer;
    let (w, h) = (w as usize, h as usize);
    let plane = |b| -> Option<&jxl_oxide::AlignedGrid<f32>> {
        fn f32_grid(b: &ImageBuffer) -> Option<&jxl_oxide::AlignedGrid<f32>> {
            match b {
                ImageBuffer::F32(g) => Some(g),
                _ => None,
            }
        }
        f32_grid(b).filter(|g| g.width() == w && g.height() == h)
    };
    let (ecs, extra) = render.extra_channels();
    if render.orientation() != 1 || ecs.iter().any(|e| e.is_black()) {
        return None;
    }
    let color: Vec<_> = render
        .color_channels()
        .iter()
        .map(plane)
        .collect::<Option<_>>()?;
    let [r, g, b] = match color[..] {
        [y] => [y, y, y],
        [r, g, b] => [r, g, b],
        _ => return None,
    };
    let alpha = match ecs.iter().position(|e| e.is_alpha()) {
        Some(i) => Some(plane(extra.get(i)?)?),
        None => None,
    };
    let q = |v: f32| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let (rr, gr, br) = (r.get_row(y), g.get_row(y), b.get_row(y));
        let ar = alpha.map(|a| a.get_row(y));
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *px = [q(rr[x]), q(gr[x]), q(br[x]), ar.map_or(255, |a| q(a[x]))];
        }
    });
    Some(out)
}

fn rgba_to_bgra(px: &mut [u8]) {
    px.par_chunks_mut(4 * 4096).for_each(|c| {
        c.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p.swap(0, 2))
    });
}

/// Shrink to the smallest size that still covers `screen_w`×`screen_h`, without enlarging.
fn shrink_to_cover(d: &mut Decoded, screen_w: u32, screen_h: u32) -> bool {
    let s = (f64::from(screen_w) / f64::from(d.width.max(1)))
        .max(f64::from(screen_h) / f64::from(d.height.max(1)));
    if s >= 1. {
        return false;
    }
    let side = (f64::from(d.width.max(d.height)) * s).ceil() as u32;
    let before = d.width;
    limit_size(d, side, false);
    d.width < before
}

fn limit_size(d: &mut Decoded, max: u32, thumb: bool) {
    if d.width <= max && d.height <= max {
        return;
    }
    let s = max as f64 / d.width.max(d.height) as f64;
    let (w, h) = (
        ((d.width as f64 * s).round() as u32).max(1),
        ((d.height as f64 * s).round() as u32).max(1),
    );
    let (ow, oh) = (d.width, d.height);
    for f in d.frames_mut() {
        if let Ok(px) = resize(f, ow, oh, w, h, thumb) {
            *f = px;
        } else {
            return;
        }
    }
    (d.width, d.height) = (w, h);
}

/// Lanczos3 resize of 4-byte pixels (`fast`: super-sampled, see `limit_size`).
pub fn resize(px: &[u8], w: u32, h: u32, nw: u32, nh: u32, fast: bool) -> Result<Vec<u8>> {
    // Premultiplying is two extra passes over the source; it changes nothing when every pixel
    // is opaque (JPEG, most photos). A transparent pixel usually shows up early.
    let opaque = px
        .par_chunks(4 * 4096)
        .all(|c| c.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    resize_with(px, w, h, nw, nh, fast, !opaque)
}

fn resize_with(
    px: &[u8],
    w: u32,
    h: u32,
    nw: u32,
    nh: u32,
    fast: bool,
    use_alpha: bool,
) -> Result<Vec<u8>> {
    use fast_image_resize::{
        FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
        images::{Image, ImageRef},
    };
    let src = ImageRef::new(w, h, px, PixelType::U8x4)?;
    let mut dst = Image::new(nw, nh, PixelType::U8x4);
    let alg = if fast {
        ResizeAlg::SuperSampling(FilterType::Lanczos3, 3)
    } else {
        ResizeAlg::Convolution(FilterType::Lanczos3)
    };
    Resizer::new().resize(
        &src,
        &mut dst,
        &ResizeOptions::new().resize_alg(alg).use_alpha(use_alpha),
    )?;
    Ok(dst.into_vec())
}

fn orient_in_place(d: &mut Decoded, o: u32) {
    if (2..=8).contains(&o) {
        let (w, h) = (d.width, d.height);
        let mut nd = (w, h);
        for f in d.frames_mut() {
            let (px, nw, nh) = orient(f, w, h, o);
            (*f, nd) = (px, (nw, nh));
        }
        (d.width, d.height) = nd;
    }
}

/// Apply EXIF orientation `o` (1..=8) to 4-byte pixels. Also used for user rotate/flip.
pub fn orient(px: &[u8], w: u32, h: u32, o: u32) -> (Vec<u8>, u32, u32) {
    let (w, h) = (w as usize, h as usize);
    let (ow, oh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; ow * oh * 4];
    out.par_chunks_mut(ow * 4).enumerate().for_each(|(y, row)| {
        for x in 0..ow {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            let s = (sy * w + sx) * 4;
            row[x * 4..x * 4 + 4].copy_from_slice(&px[s..s + 4]);
        }
    });
    (out, ow as u32, oh as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animated_thumbnail_matches_first_frame() {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        8,
                        8,
                        image::Rgba(color),
                    )))
                    .unwrap();
            }
        }
        let full = decode(
            &bytes,
            "a.gif",
            Want::Full,
            &config::Config::default(),
            None,
            None,
        )
        .unwrap();
        let thumb = thumbnail(&bytes, "a.gif", 256).unwrap();
        assert_eq!(full.more.len(), 1);
        assert_eq!(thumb.pixels, full.pixels);
        assert_ne!(thumb.pixels, full.more[0].0);
        assert!(thumb.more.is_empty());
    }

    #[test]
    fn screen_decode_keeps_source_width_and_resize_pixels() {
        let bytes = include_bytes!("../../../tests/fixtures/pngsuite-rgb8.png");
        let cfg = config::Config::default();
        let screen = decode(bytes, "rgb.png", Want::Fast, &cfg, None, Some((16, 16))).unwrap();
        let full = decode(bytes, "rgb.png", Want::Full, &cfg, None, Some((16, 16))).unwrap();
        assert_eq!(
            (screen.width, screen.height, screen.full_width),
            (16, 16, Some(32))
        );
        assert_eq!((full.width, full.height), (32, 32));
        assert_eq!(
            screen.pixels,
            resize(&full.pixels, 32, 32, 16, 16, false).unwrap()
        );
    }

    #[test]
    fn screen_copy_covers_the_screen() {
        let img = |w, h| rgba(w, h, vec![7; (w * h * 4) as usize], "test");
        // 3:2 landscape on a 16:9 screen: width is the binding side for Fill.
        let mut d = img(600, 400);
        assert!(shrink_to_cover(&mut d, 256, 144));
        assert_eq!((d.width, d.height), (256, 171));
        assert_eq!(d.pixels.len(), (256 * 171 * 4) as usize);
        assert_eq!(d.info.width, 600, "info keeps the source size");
        // Panorama: Fill needs the full height, so nothing to gain.
        let mut d = img(1000, 100);
        assert!(!shrink_to_cover(&mut d, 256, 144));
        // Already smaller than the screen: never enlarged.
        let mut d = img(100, 80);
        assert!(!shrink_to_cover(&mut d, 256, 144));
        assert_eq!(d.width, 100);
    }

    #[test]
    fn orientation_maps_corners() {
        // 2x1 image: A B
        let px = [1, 1, 1, 1, 2, 2, 2, 2];
        let (r, w, h) = orient(&px, 2, 1, 6); // 90° CW -> column A over B
        assert_eq!((w, h), (1, 2));
        assert_eq!((r[0], r[4]), (1, 2));
        let (r, _, _) = orient(&px, 2, 1, 8); // 90° CCW -> B over A
        assert_eq!((r[0], r[4]), (2, 1));
        let (r, _, _) = orient(&px, 2, 1, 2);
        assert_eq!((r[0], r[4]), (2, 1));
    }

    #[test]
    fn jxl_fast_path_matches_stream() {
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/lossy_64x48.jxl"
        ))
        .unwrap();
        let img = jxl_oxide::JxlImage::builder()
            .read(Cursor::new(&b))
            .unwrap();
        let render = img.render_frame(0).unwrap();
        let fast = jxl_rgba(&render, img.width(), img.height()).expect("fast path applies");
        let mut stream = render.stream();
        let c = stream.channels() as usize;
        let mut buf = vec![0u8; (stream.width() * stream.height()) as usize * c];
        stream.write_to_buffer(&mut buf);
        assert_eq!(fast, expand(buf, c));
    }

    #[cfg(feature = "libavif")]
    #[test]
    fn libavif_matches_avif_decode() {
        // Size from the C header (libavif 1.4, 64-bit).
        assert_eq!(std::mem::size_of::<libavif::RgbImage>(), 64);
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/test_static.avif"
        ))
        .unwrap();
        let (w, h, px) = libavif::decode(&b).unwrap();
        let avif_decode::Image::Rgb8(i) = avif_decode::Decoder::from_avif(&b)
            .unwrap()
            .to_image()
            .unwrap()
        else {
            panic!("fixture is 8-bit RGB")
        };
        assert_eq!((w as usize, h as usize), (i.width(), i.height()));
        let (_, _, rust) = par_rgba(i.width(), i.height(), i.stride(), i.buf(), |p| {
            [p.r, p.g, p.b, 255]
        });
        // libavif upsamples chroma bilinearly, avif-decode by nearest neighbour, so hard edges in
        // this test chart differ a lot; the average must stay small.
        let sum: u64 = px
            .iter()
            .zip(&rust)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let mean = sum as f64 / px.len() as f64;
        assert!(mean < 3.0, "mean channel diff {mean}");
    }

    #[cfg(feature = "libjxl")]
    #[test]
    fn libjxl_matches_jxl_oxide() {
        use std::mem::size_of;
        // Sizes from the C headers (libjxl 0.13, x86_64/aarch64).
        assert_eq!(size_of::<libjxl::BasicInfo>(), 204);
        assert_eq!(size_of::<libjxl::ColorEncoding>(), 104);
        assert_eq!(size_of::<libjxl::PixelFormat>(), 24);
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/lossy_64x48.jxl"
        ))
        .unwrap();
        let (w, h, px) = libjxl::decode(&b).unwrap();
        let img = jxl_oxide::JxlImage::builder()
            .read(Cursor::new(&b))
            .unwrap();
        let oxide = jxl_rgba(&img.render_frame(0).unwrap(), w, h).unwrap();
        assert_eq!((w, h), (img.width(), img.height()));
        let worst = px.iter().zip(&oxide).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst.unwrap() <= 3, "max channel diff {worst:?}");
    }

    #[test]
    fn expands_channels() {
        assert_eq!(
            expand(vec![1, 2, 3, 4, 5, 6], 3),
            [1, 2, 3, 255, 4, 5, 6, 255]
        );
        assert_eq!(expand(vec![7, 9], 2), [7, 7, 7, 9]);
        assert_eq!(expand(vec![7], 1), [7, 7, 7, 255]);
        let (w, h, px) = par_rgba(1, 2, 3, &[1u8, 0, 0, 2], |&v| [v, v, v, 255]);
        assert_eq!((w, h, px), (1, 2, vec![1, 1, 1, 255, 2, 2, 2, 255]));
    }

    #[cfg(feature = "libwebp")]
    #[test]
    fn libwebp_matches_image_webp_on_lossless() {
        let (w, h) = (37u32, 23u32);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 251) as u8).collect();
        let mut file = Vec::new();
        image_webp::WebPEncoder::new(&mut file)
            .encode(&px, w, h, image_webp::ColorType::Rgba8)
            .unwrap();
        assert_eq!(libwebp_rgba(&file, w, h, false).unwrap(), px);
        let mut dec = image_webp::WebPDecoder::new(Cursor::new(&file)).unwrap();
        let mut buf = vec![0; dec.output_buffer_size().unwrap()];
        dec.read_image(&mut buf).unwrap();
        assert_eq!(buf, px);
        assert!(libwebp_rgba(&file[..file.len() / 2], w, h, false).is_none());
    }

    #[test]
    fn sniffs_magic() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n....", "x"), Some(Fmt::Png));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0], "x"), Some(Fmt::Jpeg));
        assert_eq!(
            sniff(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic", "x"),
            Some(Fmt::Heif)
        );
        assert_eq!(
            sniff(b"\0\0\0\x1cftypavif\0\0\0\0avifmif1miaf", "x"),
            Some(Fmt::Avif)
        );
        assert_eq!(sniff(b"II*\0", "a.dng"), Some(Fmt::Raw));
    }

    /// CI canary: real files through the real decoders, end to end.
    #[test]
    fn svg_renders_to_size_with_straight_alpha() {
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/shapes.svg"
        ))
        .unwrap();
        let cfg = config::Config::default();
        // Rendered to cover the screen, and able to go larger on zoom.
        let f = decode(&b, "shapes.svg", Want::Fast, &cfg, None, Some((1280, 800))).unwrap();
        assert_eq!(
            (f.width, f.height, f.full_width),
            (1280, 853, Some(SVG_FULL))
        );
        let d = decode(&b, "shapes.svg", Want::Full, &cfg, None, None).unwrap();
        assert_eq!((d.width, d.height, d.full_width), (SVG_FULL, 2731, None));
        assert_eq!(
            (d.info.width, d.info.height, d.info.format),
            (120, 80, "SVG")
        );
        // Half-transparent green circle centre (90, 50) in RGBA: straight green, not darkened.
        let s = SVG_FULL as f32 / 120.;
        let (x, y) = ((90. * s) as usize, (50. * s) as usize);
        let i = (y * d.width as usize + x) * 4;
        let p = &d.pixels[i..i + 4];
        assert!(p[1] > 150 && (120..=135).contains(&p[3]), "{p:?}");
        // Outside every shape: fully transparent.
        assert_eq!(d.pixels[3], 0);
        assert_eq!(thumbnail(&b, "shapes.svg", 96).unwrap().width, 96);
        // Detected by content when the name doesn't say.
        assert_eq!(sniff(&b, "noext"), Some(Fmt::Svg));
        assert_eq!(sniff(b"<html><p>no</p></html>", "page"), None);
    }

    #[test]
    fn decodes_fixtures() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        let cfg = config::Config::default();
        for (name, w, h) in [
            ("pngsuite-rgb8.png", 32, 32),
            ("beatles-press-conference.jpg", 0, 0),
            ("synthetic-gradient-8bit.heic", 64, 32),
            ("synthetic-gradient-10bit.heic", 64, 32),
            ("test_static.avif", 0, 0),
            ("lossy_64x48.jxl", 64, 48),
            ("fujifilm-finepix-s5000.raf", 0, 0),
            ("shapes.svg", 2048, 1365),
            ("shapes.svgz", 2048, 1365),
        ] {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            let d = decode(&bytes, name, Want::Fast, &cfg, None, None)
                .unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert_eq!(d.pixels.len(), (d.width * d.height * 4) as usize, "{name}");
            assert!(d.width > 0 && d.height > 0, "{name}");
            if w > 0 {
                assert_eq!((d.width, d.height), (w, h), "{name}");
            }
            // Not a blank frame.
            assert!(
                d.pixels.chunks(4).any(|p| p[..3] != d.pixels[..3]),
                "{name} decoded to a flat image"
            );
            let t = thumbnail(&bytes, name, 128).unwrap();
            assert!(t.width <= 128 && t.height <= 128, "{name}");
        }
        let raf = std::fs::read(dir.join("fujifilm-finepix-s5000.raf")).unwrap();
        let p = decode(&raf, "x.raf", Want::Fast, &cfg, None, None).unwrap();
        assert_eq!(p.stage, Stage::RawPreview);
        let f = decode(&raf, "x.raf", Want::Full, &cfg, None, None).unwrap();
        assert_eq!(f.stage, Stage::RawFull);
        assert!(f.width >= p.width);
    }

    #[test]
    fn reduced_thumbnails_match_full_decodes() {
        use crate::ui::THUMB;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        #[allow(unused_mut)] // without the optional decoders
        let mut cases = vec![("synthetic-plasma-24mp.jpg", Fmt::Jpeg, 750)];
        #[cfg(feature = "libwebp")]
        cases.push(("synthetic-plasma-24mp.webp", Fmt::Webp, 256));
        #[cfg(feature = "system-libheif")]
        cases.push(("beatles-thumbnail.heic", Fmt::Heif, 256));
        for (name, fmt, w) in cases {
            let b = std::fs::read(dir.join(name)).unwrap();
            assert_eq!(reduced(&b, fmt, THUMB).unwrap().unwrap().width, w, "{name}");
            let t = thumbnail(&b, name, THUMB).unwrap();
            let mut full = decode_plain(&b, fmt, true).unwrap();
            limit_size(&mut full, THUMB, true);
            assert_eq!((t.width, t.height), (full.width, full.height), "{name}");
            let diff = t.pixels.iter().zip(&full.pixels);
            let mean =
                diff.map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() / t.pixels.len() as u64;
            assert!(mean <= 6, "{name}: mean difference {mean}");
        }
        // A thumbnail smaller than the card is not used.
        #[cfg(feature = "system-libheif")]
        {
            let b = std::fs::read(dir.join("beatles-thumbnail.heic")).unwrap();
            assert!(reduced(&b, Fmt::Heif, 512).unwrap().is_none());
        }
    }

    #[cfg(feature = "libwebp")]
    #[test]
    fn webp_screen_copy_decodes_at_cover_size() {
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/synthetic-plasma-24mp.webp"
        ))
        .unwrap();
        let cfg = config::Config::default();
        let cover = Some((1920, 1080));
        assert!(
            screen_scaled(&b, Fmt::Webp, Want::Fast, cover)
                .unwrap()
                .is_some()
        );
        let d = decode(&b, "x.webp", Want::Fast, &cfg, None, cover).unwrap();
        assert_eq!((d.width, d.height), (1920, 1280));
        assert_eq!(
            (d.info.width, d.info.height, d.full_width),
            (6000, 4000, Some(6000))
        );
        // Same picture as the full decode resized to that size.
        let mut full = decode_plain(&b, Fmt::Webp, false).unwrap();
        shrink_to_cover(&mut full, 1920, 1080);
        assert_eq!((full.width, full.height), (d.width, d.height));
        let diff = d.pixels.iter().zip(&full.pixels);
        let mean = diff.map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() / d.pixels.len() as u64;
        assert!(mean <= 4, "mean difference {mean}");
        // Zooming in still gets the full decode.
        let f = decode(&b, "x.webp", Want::Full, &cfg, None, cover).unwrap();
        assert_eq!(f.width, 6000);
        // EXIF orientation 6 (a quarter turn): the turned 800×1200 picture covers 200×150.
        let (w, h) = (1200u32, 800u32);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i % 251) as u8 | 1).collect();
        // Little-endian TIFF, one IFD: Model "TestCam" (stored at offset 38), Orientation 6.
        let exif = [
            b"II*\0\x08\0\0\0\x02\0".as_slice(),
            &[0x10, 0x01, 2, 0, 8, 0, 0, 0, 38, 0, 0, 0],
            &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0],
            &[0, 0, 0, 0],
            b"TestCam\0",
        ]
        .concat();
        let mut file = Vec::new();
        let mut enc = image_webp::WebPEncoder::new(&mut file);
        enc.set_exif_metadata(exif);
        enc.encode(&px, w, h, image_webp::ColorType::Rgba8).unwrap();
        let d = decode(&file, "x.webp", Want::Fast, &cfg, None, Some((200, 150))).unwrap();
        assert_eq!((d.width, d.height, d.full_width), (200, 300, Some(800)));
        assert_eq!(d.info.exif, [("Camera", "TestCam".to_string())]);
        // Zooming in keeps the EXIF and the orientation (libwebp's full decode once dropped both).
        let f = decode(&file, "x.webp", Want::Full, &cfg, None, None).unwrap();
        assert_eq!((f.width, f.height), (800, 1200));
        assert_eq!(f.info.exif, d.info.exif);
    }

    #[test]
    fn exif_skips_padding_and_unknown_values() {
        use exif::{Field, In, Rational, Tag, Value};
        let ascii = |parts: &[&[u8]]| Value::Ascii(parts.iter().map(|p| p.to_vec()).collect());
        let rational = |num, denom| Value::Rational(vec![Rational { num, denom }]);
        let info_of = |lens: &[&[u8]], f_number: Value| {
            let fields = [
                (Tag::Model, ascii(&[b"X-T3"])),
                (Tag::LensModel, ascii(lens)),
                (Tag::FNumber, f_number),
                (Tag::FocalLength, rational(75, 1)),
                (Tag::DateTimeOriginal, ascii(&[b"2021:09:18 20:20:01"])),
            ]
            .map(|(tag, value)| Field {
                tag,
                ifd_num: In::PRIMARY,
                value,
            });
            let mut w = exif::experimental::Writer::new();
            for f in &fields {
                w.push_field(f);
            }
            let mut tiff = Cursor::new(Vec::new());
            w.write(&mut tiff, false).unwrap();
            let ex = exif::Reader::new().read_raw(tiff.into_inner()).unwrap();
            let mut info = ImageInfo::default();
            fill_exif(&mut info, &ex);
            info.exif
        };
        // A lens name padded with NULs, which the reader splits into empty strings.
        let exif = info_of(&[b"XF55-200mm", b"", b"", b""], rational(48, 10));
        let lens = exif.iter().find(|(k, _)| *k == "Lens").unwrap();
        assert_eq!(lens.1, "XF55-200mm");
        assert!(exif.iter().any(|(k, v)| *k == "Aperture" && v == "f/4.8"));
        assert!(exif.contains(&("Taken", "2021-09-18 20:20:01".into())));
        // A manual lens: only padding (Fujifilm) or "----" (Sony), and an f-number of 0/0.
        for lens in [&[b"" as &[u8], b"", b""][..], &[b"----"]] {
            let exif = info_of(lens, rational(0, 0));
            let keys: Vec<_> = exif.iter().map(|(k, _)| *k).collect();
            assert_eq!(keys, ["Camera", "Focal length", "Taken"], "{exif:?}");
        }
    }

    #[test]
    fn png_text_is_not_an_animation_control_chunk() {
        let mut bytes = Vec::new();
        let mut enc = png::Encoder::new(&mut bytes, 1, 1);
        enc.set_color(png::ColorType::Rgb);
        enc.add_text_chunk("Comment".into(), "acTL is a PNG chunk type".into())
            .unwrap();
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&[25, 50, 75]).unwrap();
        writer.finish().unwrap();

        let decoded = decode(
            &bytes,
            "still.png",
            Want::Fast,
            &config::Config::default(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(decoded.pixels, [25, 50, 75, 255]);
        assert!(decoded.more.is_empty());
    }

    #[test]
    fn decodes_animations() {
        // Two-frame GIF: red then blue, 50 ms each.
        let mut gif = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif);
            for c in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                let buf = image::RgbaImage::from_pixel(4, 2, image::Rgba(c));
                let f =
                    image::Frame::from_parts(buf, 0, 0, image::Delay::from_numer_denom_ms(50, 1));
                enc.encode_frame(f).unwrap();
            }
        }
        // Two-frame APNG with the same content.
        let mut apng = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut apng, 4, 2);
            enc.set_color(png::ColorType::Rgba);
            enc.set_animated(2, 0).unwrap();
            enc.set_frame_delay(1, 20).unwrap();
            let mut w = enc.write_header().unwrap();
            for c in [[255u8, 0, 0, 255], [0, 0, 255, 255]] {
                w.write_image_data(&c.repeat(8)).unwrap();
            }
            w.finish().unwrap();
        }
        let cfg = config::Config::default();
        for (name, bytes) in [("a.gif", gif), ("a.png", apng)] {
            let d = decode(&bytes, name, Want::Fast, &cfg, None, None).unwrap();
            assert_eq!((d.width, d.height, d.more.len()), (4, 2, 1), "{name}");
            assert_eq!(d.delay_ms, 50, "{name}");
            // RGBA: first frame red, second blue.
            assert_eq!(&d.pixels[..4], &[255, 0, 0, 255], "{name}");
            assert_eq!(&d.more[0].0[..4], &[0, 0, 255, 255], "{name}");
            let mut b = decode(&bytes, name, Want::Fast, &cfg, None, None).unwrap();
            b.to_bgra();
            assert_eq!(&b.pixels[..4], &[0, 0, 255, 255], "{name}");
            assert_eq!(&b.more[0].0[..4], &[255, 0, 0, 255], "{name}");
            // Thumbnails keep only the first frame.
            assert!(thumbnail(&bytes, name, 64).unwrap().more.is_empty());
        }
    }
}

/// Release-mode timings on the 24 MP fixtures, for performance work (not run by default):
/// `cargo test --release timings -- --ignored --nocapture`
#[cfg(test)]
mod timings {
    #[test]
    fn short_ftyp_does_not_panic() {
        for n in 13..=16 {
            let mut b = b"\0\0\0\x10ftypavif".to_vec();
            b.resize(n, 0);
            let _ = super::sniff(&b, "x.avif");
        }
    }

    #[test]
    fn decoder_panic_becomes_error() {
        let e = super::contain("x.png", || -> anyhow::Result<()> { panic!("boom") }).unwrap_err();
        assert!(e.to_string().contains("panicked on x.png"));
    }

    #[test]
    fn jpeg_wider_than_16384_is_downscaled() {
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/pano-20000x8.jpg"
        ))
        .unwrap();
        let cfg = crate::config::Config::default();
        let d = super::decode(&b, "pano.jpg", super::Want::Fast, &cfg, None, None).unwrap();
        assert_eq!((d.width, d.height), (super::MAX_TEXTURE, 7));
    }

    #[test]
    fn opaque_resize_skips_alpha_without_changing_pixels() {
        let (w, h) = (97, 61);
        let px: Vec<u8> = (0..w * h * 4)
            .map(|i| {
                if i % 4 == 3 {
                    255
                } else {
                    (i * 37 % 251) as u8
                }
            })
            .collect();
        for fast in [false, true] {
            let with = super::resize_with(&px, w, h, 40, 25, fast, true).unwrap();
            assert_eq!(super::resize(&px, w, h, 40, 25, fast).unwrap(), with);
        }
        // One transparent pixel keeps the premultiplied path.
        let mut t = px.clone();
        t[3] = 0;
        let with = super::resize_with(&t, w, h, 40, 25, false, true).unwrap();
        assert_eq!(super::resize(&t, w, h, 40, 25, false).unwrap(), with);
    }

    #[test]
    #[ignore]
    fn screen_copy_bench() {
        let cfg = crate::config::Config::default();
        let b = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/synthetic-plasma-24mp.jpg"
        ))
        .unwrap();
        let d = super::decode(&b, "x.jpg", super::Want::Fast, &cfg, None, None).unwrap();
        let mut v: Vec<_> = (0..25)
            .map(|_| {
                let t = std::time::Instant::now();
                super::resize(&d.pixels, d.width, d.height, 2560, 1707, false).unwrap();
                t.elapsed()
            })
            .collect();
        v.sort();
        eprintln!("screen copy median {:.2?} min {:.2?}", v[12], v[0]);
    }

    #[test]
    #[ignore]
    fn timings() {
        let cfg = crate::config::Config::default();
        for f in ["jpg", "webp", "avif", "jxl", "heic"] {
            let b = std::fs::read(format!(
                "{}/../../tests/fixtures/synthetic-plasma-24mp.{f}",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let name = format!("x.{f}");
            let t = std::time::Instant::now();
            let full = super::decode(&b, &name, super::Want::Fast, &cfg, None, None).unwrap();
            let t_full = t.elapsed();
            let t = std::time::Instant::now();
            super::thumbnail(&b, &name, 256).unwrap();
            eprintln!(
                "{f:5} decode {t_full:>12.2?}  thumbnail {:>12.2?}",
                t.elapsed()
            );
            if f == "jpg" {
                let mut d = super::decode(&b, &name, super::Want::Fast, &cfg, None, None).unwrap();
                let t = std::time::Instant::now();
                super::shrink_to_cover(&mut d, 2560, 1440);
                eprintln!("      screen copy 24 MP -> 2560 wide {:.2?}", t.elapsed());
                for fast in [false, true] {
                    let t = std::time::Instant::now();
                    super::resize(&full.pixels, full.width, full.height, 256, 171, fast).unwrap();
                    eprintln!(
                        "      resize 24 MP -> 256 (fast: {fast}) {:.2?}",
                        t.elapsed()
                    );
                }
            }
        }
    }
}

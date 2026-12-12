# Changelog

All notable changes to this project are documented here. Format:
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed

- Large WebP images open faster: a 24 MP WebP is decoded straight at screen size, 87 → 72 ms, without a 96 MB intermediate buffer.
- Information shows the file's modified time in the system time zone instead of UTC.
- The toolbar separates its zoom, view and toolbar-mode buttons with dividers, and the "show on mouse movement" mode uses a mouse icon instead of a pointer arrow.
- Gallery thumbnails of transparent images show a checkerboard behind them, so dark content stays visible on dark cards.
- Settings pages that scroll fade out at the bottom edge instead of cutting off the last row.
- The gallery fills in faster after switching from an image: 35 cards of 24 MP photos take 0.9 s instead of 2.1 s, or 0.3 s when HEIC files carry their own thumbnail (as phone and camera photos do). JPEG thumbnails decode at reduced size, and more thumbnails decode at once (8 on Balanced, 16 on High).

### Fixed

- Information shows lens names without a trail of `"", ""` fragments, and leaves out the lens and aperture a manual lens doesn't record instead of showing `f/NaN` or Sony's `----`.
- Jump to file centers its text in the field, and the placeholder uses the same size as typed text.
- WebP images show their EXIF in Information and respect their EXIF orientation. Zooming in no longer drops the EXIF or turns a rotated WebP back to its stored orientation.
- The gallery app bar keeps its actions at the right edge, moving them below the title when space is tight.
- Folder names and expand arrows use a hand cursor. Deep folders keep room for names, larger text no longer clips, and loading new branches no longer moves keyboard focus to a different folder.
- Clicking a thumbnail no longer shifts it out from under the pointer before the second click. Failed previews show an unavailable indicator instead of retrying continuously.

## [0.4.0] - 2026-12-11

### Added

- Experimental minimal frontend `rapidimg-nsh` (Native Shell, GTK 4): shows one image and steps through its folder with the arrow keys (`cargo run --release -p rapidimg-nsh`). Not packaged.
- `F10` focuses the gallery or canvas controls. Tab moves through the controls, including Card size and Information actions, without changing views.

### Changed

- rapidimg now runs on egui with OpenGL ES (EGL) instead of GPUI and Vulkan. It shows the first image about 2× sooner (1.9–2.4×; 1.25× for HEIC, where decoding dominates; see `docs/benchmarks.md`). Packages now depend on EGL (`libglvnd`, Debian `libegl1 libwayland-egl1`) instead of the Vulkan loader.
- With no UI font set (`theme.font = "system"`), or a family that isn't installed, text uses IBM Plex Sans, else Noto Sans, as before. Characters the font lacks come from other installed fonts.
- HEIC/HEIF photos open about 40% faster (12 MP phone-style photo: 44 → 26 ms; 24 MP: 79 → 44 ms). 10-bit files now decode straight to 8 bits, which rounds the same way as before, and 8-bit files no longer take the 16-bit path. `heif.prefer_10bit` has no effect anymore.
- Large single-picture HEIC files (as some cameras and encoders write them) decode on all cores through the system libheif (24 MP: 638 → 164 ms). Tiled phone photos stay on the faster built-in decoder, which is also the fallback. `system-libheif` is now a default feature: packages depend on `libheif` (Debian: also `libheif-plugin-libde265`); without the plugin, HEIF still opens through the built-in decoder.

### Fixed

- `g g` goes to the first image, as documented; it did nothing before.
- With the gallery's folder tree focused (F6), Up/Down/Enter/Escape move, open and leave the tree. Before, the viewer's own bindings took them, so Escape left the gallery.
- A single `g` switches between the image and gallery after a short pause. Holding it no longer counts as `g g`, and two quick taps still go to the first image.
- Settings menus fit their options, and Escape closes the open menu before closing Settings. The navigation rail shows a focus outline only during keyboard navigation.
- Collapsing a populated folder no longer crashes the gallery. Keyboard navigation reveals the right row and returns to the grid when the folder tree is hidden or a thumbnail is clicked. The Card size slider now receives its arrow keys.
- Jump to file respects the focused button or result. The compact toolbar keeps its controls in groups.
- Docked and floating Information views keep the title aligned with the Dock/Float and Close buttons. Metadata scrolls below the header instead of overlapping it, and the floating title area works as a drag handle.
- Custom shortcuts can use Ctrl+C/X/V and Super chords delivered by the compositor. Unbound Ctrl+Q no longer quits the viewer.
- Jump to file has an editable search field with Wayland clipboard and IME support. Arrow keys and Enter use the same active result. Large listings are searched in the background.
- Settings reflows at large desktop text sizes. The gallery disables the Folders button when the pane cannot fit, without changing the saved-in-session choice.
- Rapid preference changes now keep the latest choice, including when closing the app. An older theme or font load cannot replace a newer one.
- The toolbar and floating Information card raise their opacity only as needed to keep text readable over photos. Desktop reduced-motion changes now apply without restarting.

## [0.3.0] - 2026-12-09

### Added

- rapidimg draws its text in your desktop font. New settings `theme.font` (default `"noctalia"`; also `"kde"`, `"gnome"`, `"system"` or a family name) and `theme.font_size` (points; `0` follows the desktop). With Noctalia it uses the shell font and text scale, and follows changes live. This also removes the startup warning about `.SystemUIFont`.
- SVG and SVGZ vector images (resvg). They render at the size the screen needs, re-render at up to 4096 px when you zoom in, and show the document's own size in the info panel. Text uses the system fonts.
- New setting `general.launch_view` (Settings → Viewing → "Open folders and archives in") picks whether a folder or archive opens in image view or the thumbnail grid. `--gallery` still forces the grid.
- The toolbar has a button that cycles how it shows: on mouse movement, always, or hidden until the `toggle_pill` key (`B`). The choice is saved as `toolbar.show`.
- The image view shows a loading indicator in the middle of the canvas while the current image is still decoding (after 150 ms, so cached and fast images never flash it).
- The gallery has a folder tree panel. It opens with the current folder or archive and its parents expanded; any folder can be collapsed or expanded, and clicking a folder or archive opens it. Archives appear as folders. The top bar's panel button hides it for the session.
- A card-size slider in the gallery's top bar resizes thumbnail cards (96–256 px), saved as `view.gallery_tile_size`.
- The Information panel and floating card have a header button that switches between the two styles (saved as `overlay.style`).
- **Settings → Performance → Memory aggressiveness** changes image and thumbnail cache sizes and neighbor preloading live. Low uses less RAM; High keeps more images ready for browsing.

### Changed

- Clicking outside the Jump to file search closes it.
- Gallery cards fill the window width: a column is added whenever it fits with at least 8 px between cards, and the leftover width is spread into the gaps instead of a blank strip on the right.
- The toolbar and gallery cards show only the file name, without its folder. File names in the toolbar and on gallery cards, and the archive name in the toolbar, use up to two lines; longer names keep their start and end and drop the middle (`IMG_2024…0042.jpg`).
- The toolbar stacks the position (`3 / 120`) above the zoom percentage, to the right of the name.
- The gallery header shows the folder or archive name instead of "Gallery", on one line with a middle ellipsis.
- Material 3 consistency pass: Information and Settings section labels share one style (primary, medium weight); the docked Information panel draws only the divider that faces the image; the trash snackbar's Undo is a real text button; the search field's icon uses the variant ink.
- Settings uses a collapsible Material 3 navigation rail with separate pages for Viewing, Performance, Appearance, Interface, and Shortcuts.
- JPEG XL decodes through the system libjxl by default, about 3× faster than jxl-oxide (24 MP: 170 → 60 ms; first image on screen 369 → 261 ms). Packages now depend on `libjxl`; jxl-oxide remains the fallback and is used by `--no-default-features` builds.
- AVIF decodes through the system libavif and dav1d by default, about 12–15% faster (24 MP: 140 → 124 ms). Packages now depend on `libavif`; avif-decode remains the fallback. Chroma is upsampled bilinearly, so hard colour edges look slightly softer than before.
- Still WebP decodes with libwebp's threaded mode, about a third faster (24 MP: 119 → 80 ms).
- Neighbouring images are prefetched only after the first image is on screen, so they never compete with it.
- Shrinking an opaque image to screen size skips alpha premultiplication, about 44% faster (24 MP → 2560 px: 31 → 18 ms), with identical pixels. This speeds up every navigation to an image that isn't cached yet.
- Gallery previews decode only the first frame of an animated image. Neighbor preloads prioritize the closest files and limit concurrent decodes.
- Opening a folder now starts on its first image instead of the thumbnail grid. Set `general.launch_view = "gallery"` for the old behavior.

### Fixed

- Built-in and GNOME color schemes now meet WCAG AA (4.5:1) contrast on container surfaces, and hovered gallery tiles, folder tree rows, and jump results pair `hover` with `on_hover` ink.
- Added keyboard navigation to the gallery folder tree (`F6` / `Shift+Tab` via `focus_tree` to move focus in/out; `Up`/`Down`/`j`/`k`, `Left`/`Right`/`h`/`l`, `Enter`/`Space`, `Escape` inside), 28×28 px chevron hit targets, and AccessKit roles/states across gallery tiles, folder tree, jump palette, Information panel, toggle icon buttons, and status/error pills.
- Checkerboard canvas background tiles a cached 240×240 texture instead of submitting per-cell quads every frame, theme/font reloads resolve off the UI thread, Information caches the folder's total size, and gallery tile labels are memoized per tile/font size.
- Resetting `theme.font` to `"system"` now restores gpui-kit's default font family on menus and popovers.
- Side-docked Information falls back to a bottom dock on narrow windows (< 600 px) so its header never clips, compact Settings dropdowns anchor top-left, gallery header titles truncate cleanly on narrow windows, gallery card height adapts to larger desktop font scales, the trash/undo toast clears the floating toolbar, canvas pan drag clears if released outside the window, the canvas loading indicator matches the 36 px spec (and shows a static `"Loading…"` pill when reduced motion is enabled via the desktop portal), and Settings notes when a color scheme is dark-only.
- Copying many files into the open folder no longer triggers one full rescan per file and a reload of every gallery thumbnail each time. Watcher events are coalesced (1500 copied files: one rescan), and unchanged files keep their thumbnails across rescans.
- After moving a file to the trash, the gallery showed the wrong thumbnails for every later file until the folder changed again.
- Moving to the trash and Undo no longer block the window. Undo probes every mounted filesystem's trash (about 60 ms here, and much longer on a slow network mount).
- The Jump to file search no longer re-scores every file on every repaint. With 100,000 files it cost 13–27 ms per frame, several times per keystroke; it now scores once per keystroke (5–9 ms).
- A failed folder rescan is now logged instead of silently ignored.
- Next/previous folder treats archives like folders: archives and sub-folders inside a folder come after its own images and before the next sibling folder, and going back returns through them. Folders without images are passed through instead of ending the jump. The search no longer runs on the UI thread.
- A decoder crash on a malformed file no longer closes the app; the file shows a decode error instead. Files of 13–15 bytes that look like AVIF/HEIF (`ftyp`) crashed the format sniffer.
- JPEGs wider or taller than 16384 px (long panoramas) failed with "width limit"; they are now downscaled like other formats.
- An archive entry whose header claims an absurd size (a corrupt or crafted zip, tar or 7z) made rapidimg abort while reserving memory; it is now an error.

## [0.2.0] - 2026-12-08

### Added

- With `folder_boundary = "next_folder"`, the next folder is listed and its first image decoded in the background once you are within `prefetch_ahead` images of the end. Stepping past the last image then shows it at once. Going backwards near the start does the same for the previous folder's last image.

### Changed

- Gallery thumbnails fill in top-down as each one decodes, instead of arriving in one burst. The first ones show sooner. Cells you scroll past quickly are no longer decoded.
- Redesigned the viewer, gallery, jump palette and settings with Material 3 tonal surfaces and controls that follow the active color scheme.
- Pointer movement anywhere over the image now shows the toolbar, not only movement near the bottom edge. It hides after the idle delay. Movement of 8 px or less is ignored, so a bumped desk or a jittery mouse doesn't bring it back. The new `toolbar.show` setting can keep it always visible, or hidden until the `b` key. The new `toolbar.opacity` setting sets its background opacity.
- Information can be a side panel or a floating card that you drag by its header (`overlay.style`), and the card has its own opacity (`overlay.floating_opacity`). The panel edge is configurable separately for wide and tall windows (`overlay.landscape_position`, default right; `overlay.portrait_position`, default top). The old switch to a bottom panel in windows narrower than 760 px is gone.
- Large images are decoded, uploaded and cached at screen size, so zoomed-out views look sharper and more neighbours stay ready. On a 1440p monitor a 24 MP photo takes about 17 MB instead of 96 MB. Full resolution loads when you zoom in, go to 100% or double-click. Set `view.full_resolution_delay_ms` (Settings → Viewing → Full resolution) to also load it after you stay on an image that long. Zoom percentages stay relative to the original image.
- Settings choices are dropdown menus. Each row shows its current value in a menu button instead of a row of buttons. Rows read as a Material 3 list, with color-scheme section headings and dividers between groups.
- Menus follow the active color scheme, including their hover highlight. Arrow keys and Enter pick an option, and Escape closes only the menu.
- Opening or pinning Information as a side panel puts metadata beside the image without covering it.
- Updated dependencies to their latest releases; the optional `system-libheif` build now uses `libheif-rs` 3.

## [0.1.0] - 2026-12-08

### Changed

- Opening an image or archive now shows the first image (or an error) in the first window
  frame, rather than mapping an empty canvas during a slow decode. Folder and `--gallery`
  launches still show the grid without waiting for a full-size image.
- Large folders populate the gallery sooner by scanning the folder once on open.
- JPEG XL decodes about 2.5× faster (24 MP: 423 → 170 ms) by converting jxl-oxide's float
  planes to RGBA in parallel instead of through its single-threaded sample stream.
- Still WebP decodes through libwebp by default (vendored, statically linked), about 2.7× faster
  (24 MP: 330 → 116 ms). Animated WebP and `--no-default-features` builds still use image-webp.
- Gallery thumbnails are faster. The 24 MP → 256 px resize now super-samples instead of running
  a full Lanczos3 pass (≈40 → 2 ms), so a 24 MP JPEG thumbnail takes 71 ms instead of 125 ms.
  `resize` no longer copies its source.
- PNG decodes about 15% faster (24 MP: 177 → 149 ms): alpha is added in parallel.
- Still PNGs skip a scan of the compressed image data when checking for animation. PNG
  comments containing `acTL` no longer prevent a still image from opening.
- AVIF decodes about 25% faster (24 MP: 190 → 146 ms); gray/RGB → RGBA expansion for WebP,
  PNG and others is parallel.

### Added

- Settings page (`Ctrl+,`): default display size, mouse wheel, folder-end behavior, sort key
  and order, info overlay trigger, color scheme and mode, and click-to-rebind key bindings.
  Changes apply at once and are saved to `rapidimg.toml` with your comments kept.
- Live config: editing `~/.config/rapidimg/rapidimg.toml` applies without a restart; an
  invalid file is reported once and ignored.
- `view.default_size`: `shrink`, `fit`, `fit_width`, `fit_height`, `fill`, `actual`.
- Info overlay shows the file name, the folder position (`14 of 128`), image count, total size,
  sort order and modified time, plus image and EXIF details. `overlay.trigger` can show it on
  mouse movement or only while `i` is held.
- `created` sort order (file birth time).
- Color schemes: KDE (`kdeglobals`), GNOME (libadwaita and the portal accent color), and
  built-in Dracula, Tokyo Night, GitHub, Nord, Gruvbox, Catppuccin, Solarized, One and Rosé Pine.
- Wayland-only GPUI + gpui-kit viewer: fit/zoom-to-cursor/pan, rotate/flip, fullscreen,
  floating bottom pill with RAW status, EXIF card, gallery grid, Ctrl+P jump palette,
  trash with undo.
- Decoders: JPEG, PNG/APNG, WebP (static + animated), GIF (animated), JPEG XL, AVIF,
  HEIF/HEIC 8/10-bit, QOI, PSD, Radiance HDR, BMP, TIFF, ICO, ~40 camera RAW formats with
  embedded-preview-then-full development.
- Directory and in-memory archive sources: zip/cbz, tar(.gz/.zst/.xz), 7z/cb7, optional rar.
- Prefetch on a dedicated decode pool, cancellation, byte-bounded texture cache.
- Folder boundary modes and sibling-folder jumps.
- Noctalia palette integration with live reload and portal dark/light.
- Configurable keybindings and `rapidimg.toml` (renamed from `config.toml`).
- `--decode-check` headless canary; `log`/`env_logger` logging (`RUST_LOG`).
- Packaging: PKGBUILD, `.deb`, AppImage; GitHub Actions building and verifying all three.

[Unreleased]: https://github.com/Alchemist-Aloha/rapidimg/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/Alchemist-Aloha/rapidimg/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Alchemist-Aloha/rapidimg/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Alchemist-Aloha/rapidimg/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Alchemist-Aloha/rapidimg/releases/tag/v0.1.0

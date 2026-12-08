# rapidimg

Wayland-only, GPU-accelerated image viewer (GPUI + gpui-kit). Spec: [docs/specs.md](docs/specs.md); all docs: [docs/README.md](docs/README.md).

```sh
rapidimg photo.jpg          # opens photo first, then scans its folder
rapidimg ~/Pictures         # gallery grid
rapidimg comic.cbz          # archive, read in memory
rapidimg --gallery <path>
```

Formats: JPEG, PNG/APNG, WebP, JPEG XL, AVIF, HEIF/HEIC (8/10-bit), QOI, PSD, Radiance HDR,
GIF, BMP, TIFF, ICO, and ~40 camera RAW formats (embedded preview first, full development after
`raw.decode_delay_ms`). Archives: zip/cbz, tar(.gz/.zst/.xz), 7z/cb7, rar/cbr (`--features unrar`).

Config: `~/.config/rapidimg/rapidimg.toml`, reloaded live. Open the settings page with `Ctrl+,`
to set the default size, wheel, folder-end and sort behavior, the info overlay (`i`) trigger,
the color scheme (Noctalia, KDE, GNOME or built-ins such as Dracula, Tokyo Night and GitHub)
and the key bindings. See [docs/configuration.md](docs/configuration.md).

Default theme: Noctalia `palettes/<Name>.json` (v5) or `colorschemes/` (v4). With a wallpaper-generated
theme, register `packaging/noctalia/colors.toml` as a Noctalia user template writing to
`~/.config/rapidimg/colors.toml`; rapidimg also reads Luciole's template output. Changes repaint live.

## Build

Needs Rust 1.100.1 (pinned in `rust-toolchain.toml`), `nasm` (AV1 SIMD in rav1d) and a C
compiler (the vendored, statically linked libwebp; `--no-default-features` for pure-Rust WebP).

```sh
cargo build --release
cargo test            # includes the real-file decode canary in tests/fixtures
cargo deb             # Debian package
packaging/appimage.sh # AppImage
```

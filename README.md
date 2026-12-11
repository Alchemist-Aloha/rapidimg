# rapidimg

A fast image viewer for Linux Wayland desktops. Point it at almost any image, or at a zip of
images, and it just opens.

- **Opens nearly everything.** Everyday photos and web images, modern formats like AVIF, HEIC and
  JPEG XL, animations, Photoshop files, and the RAW files from about 40 camera models.
- **Reads zip files and comics directly.** Open a `.zip` or `.cbz` and page through the images
  inside. Nothing is extracted to disk. tar and 7z work too.
- **Instant.** The first image starts decoding while the window is still opening, the next and
  previous images load in the background, and it draws with your GPU.
- **Stays out of the way.** The image fills the window. File info, a thumbnail grid and settings
  appear only when you ask for them.

## What it opens

| Kind | Formats |
| --- | --- |
| Photos and web images | JPEG, PNG, WebP, GIF, BMP, TIFF, ICO |
| Modern formats | AVIF, HEIC/HEIF (including iPhone photos and 10-bit), JPEG XL |
| Animations | GIF, animated PNG, animated WebP |
| Camera RAW | About 40 formats: `.cr2` `.cr3` `.nef` `.arw` `.raf` `.dng` `.rw2` `.orf` `.pef` and more |
| Vector | SVG and gzipped SVGZ, rendered sharp at screen size and re-rendered when you zoom in |
| Other | Photoshop PSD, QOI, Radiance HDR |
| Archives | `.zip` `.cbz`, `.7z` `.cb7`, `.tar` `.tar.gz` `.tar.zst` `.tar.xz`; `.rar` `.cbr` with an optional build feature |

Camera RAW files show the camera's built-in preview immediately. The full-quality version
replaces it after you stay on the photo for a moment.

## Getting started

```sh
rapidimg photo.jpg      # show the photo, then browse the rest of its folder
rapidimg comic.cbz      # page through a zip or comic, no extracting
rapidimg ~/Pictures     # open a folder at its first image
rapidimg -g ~/Pictures  # open it as a thumbnail grid instead
```

To always open folders and archives in the thumbnail grid, change Settings → Viewing →
"Open folders and archives in".

rapidimg appears in your file manager's "Open With" list for images and archives. It doesn't
make itself the default for zip files, so your archive tool keeps them unless you choose
otherwise.

When you reach the end of a folder, rapidimg moves on to the next folder automatically. Zip
files sitting next to your folders count as folders, so a shelf of comics reads straight
through. You can change this on the settings page.

## Keys

| Key | Does |
| --- | --- |
| `→` `←` (or `l` `h`, Space, Backspace) | Next / previous image |
| `]` `[` | Next / previous folder or archive |
| `+` `-`, mouse wheel | Zoom (the wheel zooms toward the cursor) |
| `f` / `1` | Fit to window / 100%. Double-click switches between them |
| Drag | Pan |
| `r` / `Shift+R`, `x` / `y` | Rotate, flip |
| `g` or `Tab`, middle-click | Thumbnail grid |
| `F10`, then `Tab` / `Shift+Tab` | Focus and move through viewer controls |
| `i` | Image info: file name, position in the folder, size and camera details |
| `Ctrl+P` | Search by filename; use arrows and Enter to open a match |
| `Delete` / `u` | Move to trash / undo |
| `F11` | Fullscreen |
| `Ctrl+,` | Settings |
| `q` or `Esc` | Quit |

## Settings

Press `Ctrl+,` to choose:

- **How images first appear:** fit to window, fit width, fit height, fill or 100%.
- **The mouse wheel:** zoom, or next and previous image.
- **The end of a folder:** go to the next folder, start the folder over, or stop.
- **Sort order:** name, modified or created date, size, or random, each ascending or descending.
- **The info panel:** toggle it with `i`, show it on mouse movement, or show it only while `i`
  is held.
- **Colors:** your Noctalia, KDE or GNOME theme, or a built-in scheme such as Dracula, Tokyo Night,
  GitHub, Nord, Gruvbox, Catppuccin, Solarized, One or Rosé Pine.
- **Any key binding.**

Changes apply immediately and are saved to `~/.config/rapidimg/rapidimg.toml`. You can also edit
that file by hand; rapidimg picks up the changes while it is running. Every option is listed in
[docs/configuration.md](docs/configuration.md).

## Install

Release builds for Arch Linux (pacman), Debian/Ubuntu (`.deb`) and a portable AppImage are
attached to each [GitHub release](https://github.com/Alchemist-Aloha/rapidimg/releases).

rapidimg needs a Wayland desktop (GNOME, KDE Plasma, Sway, Hyprland, niri and others) and a GPU
with OpenGL ES 3 through EGL (Mesa or the NVIDIA driver). It does not run on X11.

### Build from source

You need Rust 1.100.1 (installed automatically through `rust-toolchain.toml`), `nasm`, a C
compiler, and the liblzma, libjxl, libavif and libheif development libraries.

```sh
cargo build --release          # binary at target/release/rapidimg
cargo build --release --features unrar   # also open .rar / .cbr
cargo test
cargo deb                      # Debian package
packaging/appimage.sh          # AppImage
```

## More

- [docs/configuration.md](docs/configuration.md): every setting, key binding and environment
  variable.
- [docs/benchmarks.md](docs/benchmarks.md): start-up and decode times compared with other
  viewers.
- [docs/README.md](docs/README.md): developer docs (architecture, packaging, design decisions).

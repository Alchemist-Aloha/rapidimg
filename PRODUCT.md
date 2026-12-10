# Product

<!-- impeccable:product-schema 1 -->

## Users

The primary users are Linux Wayland desktop users opening and browsing local images. They want to see the file they selected, inspect it, and move to nearby images without changing tools or breaking their flow. Reviewing a camera shoot and reading a comic archive are supported workflows, not separate primary audiences.

## Product Purpose

rapidimg is a local image viewer. Success means a short time from opening a file to seeing its image, then responsive navigation, zoom and inspection. The image gets the available space; controls and metadata are easy to reach without taking over the canvas.

## Positioning

One native viewer for ordinary images, camera RAW, HEIF and image archives. An image opens with its containing folder available for navigation; a folder opens in the thumbnail gallery; an archive works as a browsable image source without extracting files to disk. RAW can show an embedded preview before developing the full image. These are ways to stay in the same viewing workflow, not reasons to turn the viewer into an editor or library manager.

## Operating Context

- Native Linux desktop app on Wayland, built with Rust and egui (eframe, OpenGL ES through EGL). No web UI or X11/XWayland fallback.
- Start from a file manager or the `rapidimg` CLI with an image, folder or archive path. `--gallery` opens the thumbnail grid directly.
- Use keyboard and mouse to move between images, zoom and pan, search filenames in the current source, and show file and EXIF information on demand.
- Settings and key bindings are user-configurable. Noctalia is the default theme source; KDE, GNOME and built-in alternatives are available.

## Capabilities and Constraints

- Image and archive launches without `--gallery` show an image or an error in the first window frame. Folder and gallery launches do not wait for full-size decode.
- Supported inputs include common raster formats, JPEG XL, AVIF, 8/10-bit HEIF and camera RAW. Archive support includes ZIP/CBZ, TAR variants and 7z/CB7; RAR/CBR is an optional build feature.
- A single-image launch does not wait for a complete directory scan. Background decoding, prefetch and thumbnail loading support navigation through large sources.
- Use the product's existing terms: **canvas**, **gallery**, **jump palette**, **Information** for the docked pane, and **RAW preview**. The mouse-triggered setting still shows a transient info overlay.

## Brand Commitments

The product name is `rapidimg`. Use its existing desktop icon and direct, task-oriented labels. The installed desktop entry describes the app as an image viewer, not a photo manager or editor.

## Evidence on Hand

- [README](README.md) and [product specification](docs/specs.md): supported workflows and behavior.
- [Configuration reference](docs/configuration.md): settings, actions and default bindings.
- [Desktop entry](packaging/rapidimg.desktop) and [app icon](packaging/rapidimg.svg): shipped name, description and icon.
- [Release benchmarks](docs/benchmarks.md) and [decode fixtures](tests/fixtures/README.md): scoped performance and format evidence. Don't turn the benchmark results into general speed guarantees.

## Product Principles

1. **Optimize time to the first useful image.** Measure open-to-image and navigation, not just how quickly an empty window appears.
2. **Keep the image central.** Put controls and metadata within reach without reserving permanent canvas space for them.
3. **Keep common actions keyboard-friendly.** Fast navigation and inspection should not require switching input devices.
4. **Keep formats in the same flow.** A folder, an archive and a camera file should feel like variations of viewing images, not separate products.

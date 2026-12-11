---
name: rapidimg
description: A full-bleed native image viewer with Material 3 controls on demand.
colors:
  primary: "#b0c6ff"
  on-primary: "#152e60"
  secondary-container: "#444a5e"
  on-secondary-container: "#dbdeec"
  surface: "#121318"
  surface-container-low: "#18191f"
  surface-container: "#1e1f25"
  surface-container-high: "#26272d"
  surface-container-highest: "#303137"
  outline: "#91939c"
  outline-variant: "#44464f"
  on-surface: "#e3e2e9"
  on-surface-variant: "#c5c6d0"
  hover: "#33353b"
  on-hover: "#e3e2e9"
  error: "#ffb4ab"
  error-container: "#594648"
  on-error-container: "#ffb4ab"
  light-primary: "#475d92"
  light-on-primary: "#ffffff"
  light-secondary-container: "#c3c8db"
  light-on-secondary-container: "#212532"
  light-surface: "#faf8ff"
  light-surface-container-low: "#f4f3fa"
  light-surface-container: "#eeedf4"
  light-surface-container-high: "#e6e5ec"
  light-surface-container-highest: "#dbdae1"
  light-outline: "#787983"
  light-outline-variant: "#c5c6d0"
  light-on-surface: "#1a1b21"
  light-on-surface-variant: "#44464f"
  light-hover: "#e2e2e9"
  light-on-hover: "#1a1b21"
  light-error: "#ba1a1a"
  light-error-container: "#e0b6bb"
  light-on-error-container: "#1a1b21"
  shadow: "#000000"
  canvas-black: "#000000"
typography:
  label:
    fontFamily: "system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.618
  body:
    fontFamily: "system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.618
  section-label:
    fontFamily: "system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 500
    lineHeight: 1.618
  query:
    fontFamily: "system-ui, sans-serif"
    fontSize: "16px"
    fontWeight: 400
    lineHeight: 1.618
  dock-title:
    fontFamily: "system-ui, sans-serif"
    fontSize: "16px"
    fontWeight: 500
    lineHeight: 1.618
  gallery-title:
    fontFamily: "system-ui, sans-serif"
    fontSize: "18px"
    fontWeight: 500
    lineHeight: 1.618
  title:
    fontFamily: "system-ui, sans-serif"
    fontSize: "20px"
    fontWeight: 500
    lineHeight: 1.618
rounded:
  thumbnail: "8px"
  row: "12px"
  peek: "16px"
  button: "20px"
  raised: "28px"
  full: "9999px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "16px"
  gutter: "24px"
components:
  button-outlined:
    textColor: "{colors.on-surface-variant}"
    rounded: "{rounded.button}"
    height: "40px"
    padding: "0px 16px"
  button-tonal:
    backgroundColor: "{colors.secondary-container}"
    textColor: "{colors.on-secondary-container}"
    rounded: "{rounded.button}"
    height: "40px"
    padding: "0px 16px"
  button-filled:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.on-primary}"
    rounded: "{rounded.button}"
    height: "40px"
    padding: "0px 16px"
  floating-toolbar:
    backgroundColor: "{colors.surface-container-high}"
    textColor: "{colors.on-surface}"
    rounded: "{rounded.raised}"
    padding: "{spacing.sm}"
    width: "440px"
  status-badge:
    backgroundColor: "{colors.surface-container-highest}"
    textColor: "{colors.on-surface-variant}"
    rounded: "{rounded.full}"
    typography: "{typography.label}"
    padding: "0px 8px"
  status-badge-strong:
    backgroundColor: "{colors.secondary-container}"
    textColor: "{colors.on-secondary-container}"
  information-dock:
    backgroundColor: "{colors.surface-container}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body}"
    rounded: "0px"
  information-peek:
    backgroundColor: "{colors.surface-container-high}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body}"
    rounded: "{rounded.peek}"
    width: "256px"
  settings-card:
    backgroundColor: "{colors.surface-container-high}"
    textColor: "{colors.on-surface}"
    rounded: "{rounded.raised}"
    typography: "{typography.body}"
    width: "800px"
    height: "640px"
  settings-rail:
    backgroundColor: "{colors.surface-container-high}"
    textColor: "{colors.on-surface-variant}"
    typography: "{typography.label}"
    width: "88px"
  settings-rail-collapsed:
    backgroundColor: "{colors.surface-container-high}"
    textColor: "{colors.on-surface-variant}"
    width: "64px"
  settings-rail-indicator:
    backgroundColor: "{colors.secondary-container}"
    textColor: "{colors.on-secondary-container}"
    rounded: "{rounded.full}"
    width: "56px"
    height: "32px"
  jump-palette:
    backgroundColor: "{colors.surface-container-high}"
    textColor: "{colors.on-surface}"
    rounded: "{rounded.raised}"
    typography: "{typography.query}"
    padding: "{spacing.md}"
    width: "560px"
  jump-field:
    backgroundColor: "{colors.surface-container-highest}"
    textColor: "{colors.on-surface}"
    rounded: "{rounded.full}"
    typography: "{typography.query}"
    padding: "4px 4px 4px 16px"
  jump-result-selected:
    backgroundColor: "{colors.secondary-container}"
    textColor: "{colors.on-secondary-container}"
    rounded: "{rounded.row}"
    typography: "{typography.query}"
    padding: "8px 16px"
  gallery-cell:
    backgroundColor: "{colors.surface-container-low}"
    textColor: "{colors.on-surface-variant}"
    rounded: "{rounded.row}"
    typography: "{typography.label}"
    padding: "{spacing.sm}"
    width: "168px"
    height: "168px"
  gallery-cell-selected:
    backgroundColor: "{colors.secondary-container}"
    textColor: "{colors.on-secondary-container}"
---

# Design System: rapidimg

## Overview

**Creative North Star: "Material 3: full-bleed image, tonal floating toolbar on demand"**

The image gets the window by default. In this native Wayland viewer, Material 3 gives controls a recognizable shape and hierarchy without putting a permanent frame around the photo. The canvas stays free of chrome until needed; the gallery uses the same roles to make scanning a set easy.

A tonal toolbar brings together viewing actions and file status. Information can take a separate slice of the window for closer reading, or appear as a short-lived peek that leaves the image in place. Search and Settings use compact, task-oriented surfaces and keep keyboard workflows intact.

**Key Characteristics:**

- Full-window canvas with a floating toolbar on demand.
- Responsive Information dock and a non-reflowing mouse peek.
- Desktop-driven light and dark roles with tonal selection.
- Compact system type, grouped controls, and visible selection.

## Colors

Colors above are fallback samples, not an imposed brand palette. Unprefixed palette tokens show the dark fallback; `light-*` shows the light fallback. Derived swatches are rounded to 8-bit sRGB for documentation. Noctalia is the default source; KDE, GNOME, custom and built-in schemes use the same semantic roles, and desktop palette changes can repaint the window live. See [palette mapping](src/palette.rs) and [color scheme configuration](docs/configuration.md#color-schemes).

When a source provides Material roles, keep them. Derive missing roles from the active scheme: the low container sits between `surface` and `surface-container`; high and highest bring in a little `on-surface`; secondary and error containers tint the base container with `primary` and `error`. Derived outlines and companion ink are chosen for contrast. These fills are opaque when derived, not alpha layers over the photograph.

### Primary

- **Primary and on-primary:** paired for the filled Done button. Keep the active palette's primary color; use contrasting label ink when the supplied pair falls below 4.5:1. Primary also outlines the active query and the selected gallery tile.

### Secondary

- **Secondary container and its ink:** key capture, active Information button, current jump result, selected gallery tile, and full RAW badge. The tonal fill signals state without making every selected control a primary action.

### Neutral

- **Surface:** canvas margins and gallery. Fullscreen or the pure-black option uses `canvas-black`; checkerboard uses `surface-container` and `hover` in 12 px squares beneath the image.
- **Container family:** low for unselected tiles; base for the dock and gallery header; high for the toolbar, peek and dialogs; highest for the query field, thumbnail loading block and neutral badges.
- **Surface ink and variant:** regular copy on surfaces, with the variant for filenames on unselected tiles, counts, hints and metadata keys. `outline` makes unselected buttons legible; `outline-variant` separates the dock from adjacent content. Error messages have their own container and ink.

**The Role-Pair Rule.** Use each container with its companion ink. Keep the active desktop scheme's roles together instead of carrying one scheme's foreground into another.

## Typography

Use the desktop's UI face (resolved by `core::font`, loaded from the system fonts); `system-ui, sans-serif` approximates it in the sidecar. There is no separate display face. The default line-height multiplier is about 1.618.

- **Titles:** Settings is 20 px, the gallery header (folder or archive name) 18 px, and Information 16 px, all medium weight.
- **Query and results:** 16 px regular; the prompt and result names truncate to one line.
- **Body and sections:** 14 px regular for settings and metadata. Section labels in Information and Settings share one M3 list-subheader style: medium weight in `primary`. The Information filename is semibold. Metadata keys are muted and values align right.
- **Labels:** 12 px regular for toolbar status, gallery names and count, source subtitles, badges and settings hints.

## Layout

Measurements are logical pixels. With no dock, canvas content uses the entire viewport. The image is centered and can be panned and scaled independently of its controls.

- **Information panel:** it docks on the edge set for the window's shape: right by default when the window is at least as wide as it is tall, top by default when it is taller. Side docks take 33% of the viewport width, capped at 344 px; top and bottom docks take 44% of the viewport height, capped at 300 px. Fit presets use the remaining content region; manual zoom and 100% keep their scale. The gallery also uses the remaining width and height. The scrollable body sits below a fixed heading and close button.
- **Mouse peek:** inset 12 px from the top and right, at 64% of content width (up to 256 px) and at most 56% of content height. It overlays rather than resizes the workspace. A pinned pane replaces the peek.
- **Floating Information card:** 300 px wide, starting 12 px from the top and right. It stays where it was dragged, clamped so its header remains inside the window. It overlays the image without resizing it.
- **Toolbar:** centered in the content region, 16 px above its lower edge, with 8 px side insets and a 440 px maximum width. By default any pointer movement over the image shows it until the idle delay passes, and it stays up while hovered. Settings can make it permanent or key-toggled. Zoom controls and viewer tools wrap as groups, below a single status line.
- **Folder tree (gallery):** a left panel on `surface-container-low` with an `outline-variant` divider, 30% of the gallery width clamped to 180–280 px, hidden below 480 px or by the header's panel toggle (tonal while shown). Rows are at least 32 px and grow with the text. Indentation advances 16 px per level until it would crowd the name. The row, including its non-selectable name, and the 28 px expand arrow use a hand cursor. The open location uses the secondary container with medium weight; other rows use the variant ink and the hover tint.
- **Gallery:** a tonal header keeps the folder or archive title and image count at the left and one group of actions at the right. The group moves to its own right-aligned row when the title needs more room. Tiles are square at the default font size and follow `view.gallery_tile_size` (168 px by default, 96–256 px). Columns use `max(1, floor((grid width − 24 + 8) / (tile + 8)))`; spare width is spread into the column gaps. Rows have a tile + 12 px pitch at the default font size.
- **Task overlays:** Settings centers at up to 800 × 640 px. The backdrop inset is 24 px, or 8 px below 600 px viewport width. The header sizes from the title and Done button; at short heights the save-path footer joins the scrollable page. The rail uses icons when labels cannot fit. The jump palette centers horizontally at up to 560 px, 40 px from the top with 12 px inner padding.

## Elevation & Depth

**The Flat-Until-Needed Rule.** Separate adjacent areas with tone and outlines; reserve shadows for surfaces that actually float above content.

- **Medium shadow:** floating toolbar, mouse peek, floating Information card and viewer feedback. Two black 10% shadows: `0 4px 6px -1px` and `0 2px 4px -2px`.
- **Large shadow:** Settings and jump palette. Two black 10% shadows: `0 10px 15px -3px` and `0 4px 6px -4px`.
- **Scrims:** Settings dims the viewport at 45% shadow opacity; jump palette at 35%. Clicking either scrim closes its surface. Neither blurs the image. The dock is flat with a one-pixel `outline-variant` divider on the edge facing the image and no scrim; the peek also has no scrim.

## Shapes

Raised toolbar and dialog surfaces have 28 px corners. The peek uses 16 px, while gallery tiles and search rows use 12 px. Action buttons are 40 px high with 20 px corners; the query and badges use full rounding. The dock stays square against the workspace boundary. Gallery tiles reserve a two-pixel stroke even when not selected, so selection does not shift their contents. Image pixels are neither rounded nor cropped to fit the UI.

## Components

- **Actions:** a Settings menu button or idle binding is outlined; key capture is filled tonal. Done is filled primary; Reset uses primary-colored text. Text buttons have 16 px horizontal padding. Icon actions are 36 × 40 px, with tooltips and accessible labels. Native button hover and press add an 8% or 12% foreground state layer, respectively.
- **Floating toolbar:** a two-line filename (last path component only), then for archives the archive name as muted two-line text up to 108 px wide, then RAW and loading badges, then position stacked above zoom, all above grouped zoom, fit, gallery, jump, Information and Settings actions. The RAW preview badge uses the highest neutral container; full RAW uses the secondary container. Information uses a tonal button while visible. A final show-mode button (pointer, pin or eye-off icon) cycles mouse → always → key-toggled, saves `toolbar.show`, and flashes the new mode at the top. The background is `surface-container-high` at the configured opacity (100% by default); text keeps full-strength ink.
- **Information:** the `Information` action pins or closes the dock; key toggle and key hold also open it according to the configured info overlay trigger. Mouse movement in mouse mode shows the compact, titleless peek, which hides after the configured idle delay (2500 ms by default). Both start with filename and source context; show image and EXIF details only for the matching canvas image. Gallery information stops at file and folder context. The floating style uses one card for every trigger. It has the same heading, dock/float switch and close action as the panel (the switch saves `overlay.style`), its heading is the drag handle (open-hand cursor), and its background uses `surface-container-high` at the configured card opacity.
  - In both docked and floating forms, align the title to the metadata's left inset and center it vertically with the trailing Dock/Float and Close actions. The metadata scrolls independently below that row. Only the floating title area doubles as a drag handle; its buttons remain separate targets.
  - On photo-backed Information and toolbar surfaces, retain the requested translucency only where text remains readable over any photo. Keep the original request in Settings; apply the contrast floor to rendering, not to the saved value.
- **Gallery tile:** a contained thumbnail above a filename (last path component only), with two reserved lines so thumbnails in a row stay aligned. Loading shows a neutral block; an unavailable preview shows an Information icon. Long names lose their middle. Low tonal fill at rest, hover tint on unselected tiles, and tonal fill plus a primary outline for the current tile. Click selects without moving the tile; double-click or Enter opens the canvas.
- **Jump palette:** an editable search field and Close action share a rounded container. The field has native caret, selection, clipboard and composition support. Up/Down move one active result while the field keeps focus; Enter opens it. At most 12 rows appear, with distinct searching and no-match states.
- **Settings:** a fixed Settings title and Done action sit above an 88 px left rail and a separate page surface on `surface-container`; the save location stays in the footer.
  - Viewing, Performance, Appearance, Interface, and Shortcuts each have an icon destination. The active destination uses a 56 × 32 px secondary-container indicator; a separate outline indicates keyboard focus, not selection. Interface groups Toolbar and Information and uses a layout icon.
  - A fixed rail button toggles icon-only mode. Tooltips name destinations when labels are hidden; the selection pill and page title stay visible. Shortcuts uses a keyboard icon.
  - Rows are at least 48 px tall at regular width, with the label on the left and control on the right. Below 600 px viewport width the rail stays left and each row puts the label above its control.
  - A setting with options is an outlined menu button showing its current value and a dropdown caret. Its menu on `surface-container` fits the option labels and leading checkmark, with a hover or keyboard focus state layer. Tall menus scroll within the window.
  - Key-binding rows put an optional Reset text button before the binding button.
  - Changes apply immediately; there is no Save bar.
- **Canvas loading indicator:** when the current image has not reached the screen after 150 ms, an indeterminate primary circular indicator (36 px) sits centered on the canvas in a 56 px `surface-container-high` circle with the medium shadow, so it reads over any photo. It disappears as soon as the image (or an error) arrives.
- **Feedback:** simple rounded messages for loading, errors, folder boundaries and undo, not permanent chrome. Boundary feedback lasts 1200 ms, and a toast lasts 5000 ms. The trash toast is an M3 snackbar on the inverse surface (`on-surface` fill, `surface` ink) with a 32 px text button for Undo in the same ink, since the scheme has no inverse primary. Controls appear and dismiss without an authored transition.

The [sidecar](.impeccable/design.json) previews translate the native components to standalone HTML using the dark fallback. Browser focus outlines are preview affordances, not additional native styling. The swatch ramps illustrate the fallback colors; desktop themes supply roles, not fixed ramps.

## Do's and Don'ts

### Do

- **Do** give the canvas the full window until controls are needed or Information is docked.
- **Do** keep manual zoom at its chosen scale when the dock changes the workspace.
- **Do** distinguish hover, current selection and the primary completion action at a glance.
- **Do** check light, dark and desktop-supplied schemes, and preserve keyboard access to viewing actions.

### Don't

- **Don't** replace on-demand controls with a permanent canvas toolbar or sidebar.
- **Don't** hard-code fallback colors into native components or use the accent as decoration.
- **Don't** shadow gallery tiles or blur the image below a dialog.
- **Don't** crop contained thumbnails or round image pixels to match their controls.

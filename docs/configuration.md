# Configuration

File: `$XDG_CONFIG_HOME/rapidimg/rapidimg.toml` (usually `~/.config/rapidimg/rapidimg.toml`).
Every key is optional.

- **Live reload:** the file is watched. Saving it applies the change without a restart, except
  `performance.decode_threads`, `general.start_fullscreen` and `general.borderless`, which need a restart.
  `general.launch_view` only matters at launch.
- **Invalid file:** at startup it is logged and defaults apply. While running it is logged and
  toasted once, and the current settings stay.
- **Settings (`Ctrl+,`):** use the left rail to switch between Viewing, Performance, Appearance,
  Interface, and Shortcuts. Changes apply immediately and preserve unrelated keys and comments.
  The rail's top button switches to icons only and remembers the choice until rapidimg exits.
  When labels do not fit, rapidimg temporarily uses icons with tooltips without changing that choice.
  **Tab** and **Shift+Tab** move between controls. With a rail item focused, **↑ / ↓** switch pages.
  In a menu, **↑ / ↓** move between choices and **Enter** picks one. **Escape** or **Tab**
  closes the menu and returns focus to its button; press **Escape** again to close Settings.
  **Interface** contains the Toolbar and Information panel controls.

## Reference

| Key | Default | Values / meaning |
| --- | --- | --- |
| `general.start_fullscreen` | `false` | Open fullscreen |
| `general.sort_by` | `"natural"` | `natural`, `name`, `modified`, `created` (birth time; mtime where unavailable, e.g. archives), `size`, `random` |
| `general.sort_descending` | `false` | Reverse the order |
| `general.include_archives` | `true` | Archives count as folders in folder jumps and the gallery folder tree; a folder holding only archives opens the first |
| `general.borderless` | `false` | Request no decorations (tiling compositors) |
| `general.launch_view` | `"image"` | View a folder or archive opens in at launch: `image` (first image) or `gallery` (thumbnail grid). `--gallery` always opens the grid, and an image file always opens in image view |
| `view.default_size` | `"shrink"` | Size of each new image: `shrink` (fit, never upscale), `fit`, `fit_width`, `fit_height`, `fill` (cover), `actual` (100%) |
| `view.gallery_tile_size` | `168` | Gallery card size in logical px, 96–256 (out-of-range values are clamped). The gallery's card-size slider sets it |
| `view.full_resolution_delay_ms` | `0` | Pause on an image before its full resolution replaces the screen-size copy. `0` (default) disables the timer, so full resolution loads only when you zoom in or go to 100% |
| `overlay.trigger` | `"toggle"` | When Information shows: `toggle` (the key turns it on and off), `mouse` (a temporary card on movement; the key pins it), `hold` (while the key is held) |
| `overlay.hide_delay_ms` | `2500` | Idle time before the `mouse` Information card and the `mouse` toolbar hide |
| `overlay.style` | `"panel"` | `panel`: a pane beside the image (the image region shrinks). `floating`: a card over the image that you move by dragging its header. In this release the card's position is not saved between runs. The header's dock/float button switches and saves this |
| `overlay.landscape_position` | `"right"` | Panel edge when the window is at least as wide as it is tall: `left`, `right`, `top`, `bottom` |
| `overlay.portrait_position` | `"top"` | Panel edge when the window is taller than it is wide |
| `overlay.floating_opacity` | `100` | Requested floating card opacity in percent, 10–100; raised when needed to keep text readable over photos |
| `toolbar.show` | `"mouse"` | Bottom toolbar: `mouse` (pointer movement of more than 8 px over the image shows it; it hides after `overlay.hide_delay_ms` idle), `always`, `key` (hidden until `toggle_pill`). The toolbar's own show-mode button cycles and saves these |
| `toolbar.opacity` | `100` | Requested toolbar opacity in percent, 10–100; raised when needed to keep text readable over photos |
| `navigation.folder_boundary` | `"next_folder"` | At first/last image: `stop`, `wrap` (repeat folder), `next_folder`. With `next_folder`, nearby directories and random-access ZIP/TAR archives can preload in the background |
| `navigation.scroll_action` | `"zoom"` | Wheel: `zoom` (to cursor) or `navigate`; `Ctrl`+wheel always zooms |
| `navigation.prefetch_ahead` | from preset | Override the number of images preloaded ahead |
| `navigation.prefetch_behind` | from preset | Override the number of images preloaded behind |
| `performance.memory_aggressiveness` | `"balanced"` | `low`, `balanced`, or `high`. Changes cache and preload behavior live; see [Memory presets](#memory-presets) |
| `performance.cache_limit_mb` | from preset | Override the decoded image cache budget in MiB. `0` retains only the displayed image and disables image preloading |
| `performance.decode_threads` | `0` | Decode pool size; `0` = cores − 1 |
| `performance.upscale_filter` | `"linear"` | `linear`, `nearest` (accepted; currently always samples linearly) |
| `raw.mode` | `"preview_then_full"` | `preview_then_full`, `full_only`, `preview_only` |
| `raw.decode_delay_ms` | `150` | Pause on an image before the full RAW development starts |
| `raw.white_balance` | `"camera"` | `camera`, `auto`, `daylight` |
| `raw.color_space` | `"srgb"` | `srgb`, `display_p3` |
| `raw.auto_decode_on_zoom` | `true` | Develop the full RAW at once when zooming past 100% |
| `heif.prefer_10bit` | `true` | No effect; still accepted. 10-bit HEIF always decodes straight to rounded 8 bits |
| `theme.source` | `"noctalia"` | Color scheme, see [Color schemes](#color-schemes) |
| `theme.mode` | `"auto"` | `auto` (scheme's own mode, then portal color-scheme), `dark`, `light` |
| `theme.noctalia_config_dir` | `""` | Override; else `$NOCTALIA_CONFIG_HOME`, else `~/.config/noctalia` |
| `theme.canvas_background` | `"surface"` | `surface`, `pure_black`, `checkerboard` (fullscreen is always black) |
| `theme.font` | `"noctalia"` | UI font, see [Fonts](#fonts) |
| `theme.font_size` | `0` | UI font size in points, applied to body text; `0` follows `theme.font`'s source |

## Memory presets

In **Settings → Performance → Memory aggressiveness**, pick how much RAM rapidimg
can use to keep recently viewed and upcoming images ready.

| Preset | Image cache | Thumbnail cache | Preload ahead / behind | Concurrent preloads / thumbnails |
| --- | ---: | ---: | ---: | ---: |
| Low | 128 MiB | 32 MiB | 0 / 0 | 0 / 1 |
| Balanced | 512 MiB | 128 MiB | 2 / 1 | 1 / 8 |
| High | 1,024 MiB | 256 MiB | 4 / 2 | 2 / 16 |

Explicit `cache_limit_mb`, `prefetch_ahead`, and `prefetch_behind` in the TOML file override
their preset values. With explicit prefetch counts, Low allows one speculative decode.
A lower budget evicts cached images immediately without unloading the open image or visible
gallery cells. These are decoded pixel budgets, not whole-process RAM limits: in-progress
decoders, archive data, the GPU, and a single large image may use additional memory.

## Keybindings

Override any action in `[keys]`; the list replaces that action's defaults:

```toml
[keys]
next = ["n", "right"]
trash = []            # unbind
```

| Action | Defaults | Notes |
| --- | --- | --- |
| `next` / `prev` | `right` `l` `space` `pagedown` / `left` `h` `backspace` `pageup` | Gallery: move selection |
| `first` / `last` | `home` `g g` / `end` `shift-g` | |
| `next_folder` / `prev_folder` | `]` `shift-right` / `[` `shift-left` | Ignores `folder_boundary`. Walks the folder tree in order: a folder, then its sub-folders and archives, then its next sibling; folders without images are skipped. Stays inside your home folder (or `/mnt/<disk>`-style top folder) |
| `zoom_in` / `zoom_out` | `+` `=` / `-` `_` | |
| `fit` / `actual` | `f` / `1` `0` | Double-click toggles 100% ↔ `view.default_size` |
| `pan_left` `pan_right` `pan_up` `pan_down` | `a` `d` `w` `s`, `ctrl-arrows` | Left-drag pans |
| `rotate_cw` / `rotate_ccw` | `r` / `shift-r` | |
| `flip_h` / `flip_v` | `x` / `y` | |
| `toggle_raw` | `shift-e` | Embedded preview ↔ full development |
| `toggle_gallery` | `g` `tab` | Middle-click too |
| `focus_tree` | `f6` `shift-tab` | Move keyboard focus between the gallery grid and folder tree |
| `focus_controls` | `f10` | Focus gallery, canvas toolbar, and visible Information controls. Tab / Shift+Tab move, Enter or Space activates, Escape returns to the viewer |
| `toggle_info` / `toggle_pill` | `i` / `b` | Show Information per `overlay.trigger` / flip the toolbar from its `toolbar.show` default (pin, hide or show) |
| `settings` | `ctrl-,` | Settings page; `escape` or `ctrl-,` closes it |
| `fullscreen` | `f11` | |
| `trash` / `undo` | `delete` / `ctrl-z` `u` | Directories only; undo restores from the trash |
| `palette` | `ctrl-p` | Search filenames in the current source. Edit or paste in the field, use Up/Down to choose a match and Enter to open it |
| `move_up` / `move_down` | `up` `k` / `down` `j` | Gallery rows |
| `confirm` | `enter` | Open the gallery selection |
| `escape` | `escape` | Close the open menu or popover → close Settings or search → leave focused viewer controls, tree or gallery → quit |
| `quit` | `q` | |

When `g` is also the start of `g g`, rapidimg waits 350 ms for a second tap; holding the key
does not count as a second tap. Outside a focused control group or dialog, `Tab` switches
views without a delay. The Folders button needs 480 logical px of gallery width; the previous
open/closed choice returns when there is room.

By default, moving the pointer over the image reveals the toolbar, and it hides again after
`overlay.hide_delay_ms` of stillness. It stays up while the pointer is on it. The toolbar's
Information button pins Information, either as a panel on the configured edge or as the floating
card. In panel style, the `mouse` trigger shows only a temporary card until Information is pinned.
A panel changes fit sizes and gallery columns, but keeps manual zoom at the same scale. Settings
shows the card-opacity row only for the floating style, and the two panel-position rows only for
the panel style.
Desktop reduced motion takes effect live: loading uses a static message, and UI fades and
programmed scroll transitions are disabled. It does not pause animated images.

On the **Shortcuts** page, select a binding and press the new key to replace that action's keys
(written as `[keys] <action> = ["<key>"]`). **Esc** cancels capture; **Reset** removes the override. To give an action
several keys, edit the file.

## Color schemes

| `theme.source` | Colors from |
| --- | --- |
| `noctalia` | Noctalia's active palette (below); the default |
| `kde` | `$XDG_CONFIG_HOME/kdeglobals` (the active Plasma color scheme); dark/light follows its window background |
| `gnome` | libadwaita colors, light or dark per `theme.mode`, accent from the portal (`accent-color`) |
| `custom` | Only `~/.config/rapidimg/colors.toml` |
| `dracula`, `tokyo_night`, `github`, `nord`, `gruvbox`, `catppuccin`, `solarized`, `one`, `rose_pine` | Built in; dark or light variant per `theme.mode` (Dracula is dark only) |

## Fonts

| `theme.font` | Family and size from |
| --- | --- |
| `noctalia` | Noctalia's `[shell] font_family` and `[accessibility] font_scale` (its config dir, then the state-dir `settings.toml` its settings page writes); the default. Follows changes live |
| `kde` | `[General] font=` in `$XDG_CONFIG_HOME/kdeglobals`. Follows changes live |
| `gnome` | `org.gnome.desktop.interface font-name`, read through the settings portal at start |
| `system` | IBM Plex Sans, else Noto Sans, else egui's built-in font |
| any other value | That family, e.g. `"Inter"` |

When the source sets no font, the `system` default is used. Trailing style words in desktop font
names are dropped (`FiraCode Nerd Font Med` → `FiraCode Nerd Font`) because only base family
names are matched. A family that isn't installed falls back to the `system` default, with one
warning in the log. Glyphs the font lacks come from other system fonts (through fontconfig).
Desktop sizes are points: body text is drawn at that size and the rest of the UI scales with it.
Noctalia's `font_scale` scales the default size.

## Noctalia palettes

- Named palettes: `palettes/<Name>.json` (v5, `dark`/`light` objects with snake_case roles)
  or `colorschemes/<Name>/<Name>.json` (v4, `mPrimary`-style keys).
- Wallpaper-generated themes: add the shipped template to Noctalia's config:

  ```toml
  [theme.templates.user.rapidimg]
  input_path = "/usr/share/rapidimg/noctalia/colors.toml"
  output_path = "$XDG_CONFIG_HOME/rapidimg/colors.toml"
  ```

  rapidimg also reads Luciole's `~/.config/luciole/colors.toml` when present. Edits repaint live.

Roles used: `surface`, `surface_container`, `outline_variant`, `shadow`, `on_surface`,
`on_surface_variant`, `primary`, `on_primary`, `hover`, `on_hover`, `error`.
Schemes can also supply `surface_container_low`, `surface_container_high`,
`surface_container_highest`, `outline`, `secondary_container`, `on_secondary_container`,
`error_container` and `on_error_container`. Missing roles are derived from the selected palette.
Filled buttons keep the palette's primary color and use a contrasting label when the supplied
`on_primary` would be hard to read.

## Environment

| Variable | Effect |
| --- | --- |
| `RUST_LOG` | Log filter, e.g. `rapidimg=debug` |
| `NOCTALIA_CONFIG_HOME` | Noctalia config directory |
| `XDG_CONFIG_HOME` | Base for `rapidimg/`, `noctalia/`, `luciole/` |
| `RAPIDIMG_TITLE_PREFIX` | Prefix for window titles (test harnesses) |

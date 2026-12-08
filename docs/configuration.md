# Configuration

File: `$XDG_CONFIG_HOME/rapidimg/config.toml` (usually `~/.config/rapidimg/config.toml`).
Every key is optional. An invalid file is logged and ignored (defaults apply).

## Reference

| Key | Default | Values / meaning |
| --- | --- | --- |
| `general.start_fullscreen` | `false` | Open fullscreen |
| `general.sort_by` | `"natural"` | `natural`, `name`, `modified`, `size`, `random` |
| `general.sort_descending` | `false` | Reverse the order |
| `general.include_archives` | `true` | Archives count as sibling folders; a folder holding only archives opens the first |
| `general.borderless` | `false` | Request no decorations (tiling compositors) |
| `navigation.folder_boundary` | `"next_folder"` | At first/last image: `stop`, `wrap`, `next_folder` |
| `navigation.scroll_action` | `"zoom"` | Wheel: `zoom` (to cursor) or `navigate`; `Ctrl`+wheel always zooms |
| `navigation.prefetch_ahead` | `2` | Images decoded ahead |
| `navigation.prefetch_behind` | `1` | Images decoded behind |
| `performance.cache_limit_mb` | `512` | Decoded-texture cache budget |
| `performance.decode_threads` | `0` | Decode pool size; `0` = cores − 1 |
| `performance.upscale_filter` | `"linear"` | `linear`, `nearest` (accepted; GPUI currently always samples linearly) |
| `raw.mode` | `"preview_then_full"` | `preview_then_full`, `full_only`, `preview_only` |
| `raw.decode_delay_ms` | `150` | Pause on an image before the full RAW development starts |
| `raw.white_balance` | `"camera"` | `camera`, `auto`, `daylight` |
| `raw.color_space` | `"srgb"` | `srgb`, `display_p3` |
| `raw.auto_decode_on_zoom` | `true` | Develop the full RAW at once when zooming past 100% |
| `heif.prefer_10bit` | `true` | Decode 10-bit HEIF at 16 bits and round to 8 (instead of in-decoder truncation) |
| `theme.source` | `"noctalia"` | `noctalia` or `custom` (only `~/.config/rapidimg/colors.toml`) |
| `theme.mode` | `"auto"` | `auto` (Noctalia mode, then portal color-scheme), `dark`, `light` |
| `theme.noctalia_config_dir` | `""` | Override; else `$NOCTALIA_CONFIG_HOME`, else `~/.config/noctalia` |
| `theme.canvas_background` | `"surface"` | `surface`, `pure_black`, `checkerboard` (fullscreen is always black) |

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
| `next_folder` / `prev_folder` | `]` `shift-right` / `[` `shift-left` | Ignores `folder_boundary` |
| `zoom_in` / `zoom_out` | `+` `=` / `-` `_` | |
| `fit` / `actual` | `f` / `1` `0` | Double-click toggles 100% |
| `pan_left` `pan_right` `pan_up` `pan_down` | `a` `d` `w` `s`, `ctrl-arrows` | Left-drag pans |
| `rotate_cw` / `rotate_ccw` | `r` / `shift-r` | |
| `flip_h` / `flip_v` | `x` / `y` | |
| `toggle_raw` | `shift-e` | Embedded preview ↔ full development |
| `toggle_gallery` | `g` `tab` | Middle-click too |
| `toggle_info` / `toggle_pill` | `i` / `b` | |
| `fullscreen` | `f11` | |
| `trash` / `undo` | `delete` / `ctrl-z` `u` | Directories only; undo restores from the trash |
| `palette` | `ctrl-p` | Fuzzy jump to a file |
| `move_up` / `move_down` | `up` `k` / `down` `j` | Gallery rows, palette results |
| `confirm` | `enter` | Open gallery selection / palette result |
| `escape` | `escape` | Close palette → leave gallery → quit |
| `quit` | `q` | |

`g` is both a binding and the start of `g g`: GPUI waits briefly for the second key.

## Theme from Noctalia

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

## Environment

| Variable | Effect |
| --- | --- |
| `RUST_LOG` | Log filter, e.g. `rapidimg=debug` |
| `NOCTALIA_CONFIG_HOME` | Noctalia config directory |
| `XDG_CONFIG_HOME` | Base for `rapidimg/`, `noctalia/`, `luciole/` |
| `RAPIDIMG_TITLE_PREFIX` | Prefix for window titles (test harnesses) |

---
version: 1
slug: "src-viewer-rs"
primary_target: "src/viewer.rs"
related_targets: ["src/palette.rs","src/material.rs"]
---

# rapidimg desktop viewer

Mode: Operate. One native Wayland window: canvas, gallery, metadata, search and settings. Preserve first-frame decode, all navigation and shortcuts, and live desktop scheme support.

## Direction contract

**THESIS:** Give the image the entire canvas by default. Material 3 organizes controls without making a permanent frame around the photograph.

**OWN-WORLD:** True tonal containers, filled-tonal selection, outlined choices, a layered type scale, grouped shape and visible state cues. Use the active desktop scheme, with derived roles where missing; neither light nor dark is forced.

**STORY:** Open an image, reveal the controls, find or compare another file, and inspect metadata without covering the image.

**FIRST VIEWPORT:** Full-bleed canvas. One tonal floating toolbar at the lower edge, shown on demand, with grouped view/navigation actions and file status. The signature is an information pane that opens beside the canvas, or below on narrow windows. Fit modes use the remaining space; manual zoom scale is retained. Pointer-triggered transient info stays compact and does not resize the canvas.

**FORM:** seed: none (pinned) — “Material 3: full-bleed image, tonal floating toolbar on demand”.

**FINISH:** unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

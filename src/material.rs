//! Native Material 3 surfaces and controls for the viewer.

use crate::palette::Palette;
use gpui_kit::assets::IconName;
use gpui_kit::base::v_flex;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AssetSource, Div, ElementId, FontWeight, Hsla, ParentElement, Result, SharedString,
    Styled, div, px,
};
use std::borrow::Cow;

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Archive,
        Keyboard,
        LayoutGrid,
        MousePointer,
        Pin,
        PictureInPicture2
    ]
);

/// Component defaults plus the keyboard symbol used in Settings.
pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(icon) = ExtraIcons.load(path)? {
            return Ok(Some(icon));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        Ok(paths)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Emphasis {
    Text,
    Outlined,
    Tonal,
    Filled,
}

pub(crate) fn button(
    id: impl Into<ElementId>,
    p: &Palette,
    emphasis: Emphasis,
    cx: &App,
) -> Button {
    let (fill, foreground) = match emphasis {
        Emphasis::Text => (None, p.primary),
        Emphasis::Outlined => (None, p.on_surface_variant),
        Emphasis::Tonal => (Some(p.secondary_container), p.on_secondary_container),
        Emphasis::Filled => (Some(p.primary), p.on_primary),
    };
    let button = action(id, fill, foreground, cx).px(px(16.0));
    match emphasis {
        Emphasis::Outlined => button.border_1().border_color(p.outline),
        _ => button,
    }
}

pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    label: &'static str,
    icon: IconName,
    p: &Palette,
    selected: bool,
    cx: &App,
) -> Button {
    let (fill, foreground) = if selected {
        (Some(p.secondary_container), p.on_secondary_container)
    } else {
        (None, p.on_surface_variant)
    };
    action(id, fill, foreground, cx)
        .w(px(36.0))
        .icon(icon)
        .toggled(selected)
        .tooltip(label)
        .accessibility_label(label)
}

/// A rail destination with a separate tonal indicator and a label in expanded mode.
pub(crate) fn rail_button(
    id: impl Into<ElementId>,
    label: &'static str,
    icon: IconName,
    p: &Palette,
    selected: bool,
    collapsed: bool,
    cx: &App,
) -> Button {
    let ink = if selected {
        p.on_surface
    } else {
        p.on_surface_variant
    };
    action(id, None, ink, cx)
        .w(if collapsed { px(56.) } else { px(80.) })
        .h(if collapsed { px(48.) } else { px(64.) })
        .px_0()
        .rounded(px(14.))
        .accessibility_label(label)
        .toggled(selected)
        .when(collapsed, |b| b.tooltip(label))
        .child(
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(56.))
                        .h(px(32.))
                        .rounded_full()
                        .when(selected, |d| d.bg(p.secondary_container))
                        .child(Icon::new(icon).size(px(20.)).text_color(if selected {
                            p.on_secondary_container
                        } else {
                            ink
                        })),
                )
                .when(!collapsed, |d| {
                    d.child(div().text_xs().font_weight(FontWeight::MEDIUM).child(label))
                }),
        )
}

fn action(id: impl Into<ElementId>, fill: Option<Hsla>, foreground: Hsla, cx: &App) -> Button {
    let state_layer = |opacity| {
        let layer = foreground.opacity(opacity);
        fill.map_or(layer, |base| base.blend(layer))
    };
    let variant = ButtonCustomVariant::new(cx)
        .foreground(foreground)
        .hover(state_layer(0.08))
        .active(state_layer(0.12));
    let button = Button::new(id)
        .custom(variant)
        .h(px(40.0))
        .rounded(px(20.0))
        .font_weight(FontWeight::MEDIUM);
    // Kit's custom variant tints its resting color. Apply the actual opaque
    // role to the resting style while Kit handles the pointer state layers.
    match fill {
        Some(fill) => button.bg(fill),
        None => button,
    }
}

/// A text action on an inverse-surface snackbar. The palette has no inverse primary,
/// so it uses the snackbar's own ink to stay legible in every scheme.
pub(crate) fn inverse_text_button(id: impl Into<ElementId>, p: &Palette, cx: &App) -> Button {
    action(id, None, p.surface, cx).h(px(32.0)).px(px(12.0))
}

/// M3 list subheader (title small, primary): Information sections and Settings groups.
pub(crate) fn section(title: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex_none()
        .pt_2()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.primary)
        .child(title.into())
}

pub(crate) fn dialog(p: &Palette) -> Div {
    container(p).p_6().shadow_lg()
}

pub(crate) fn toolbar(p: &Palette) -> Div {
    container(p).p_2().shadow_md()
}

fn container(p: &Palette) -> Div {
    div()
        .rounded(px(28.0))
        .bg(p.surface_container_high)
        .text_color(p.on_surface)
}

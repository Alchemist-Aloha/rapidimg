//! Native Material 3 surfaces and controls for the viewer.

use crate::palette::Palette;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::{
    App, Div, ElementId, FontWeight, Hsla, ParentElement, SharedString, Styled, div, px,
};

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
        .tooltip(label)
        .accessibility_label(label)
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

pub(crate) fn section(title: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex_none()
        .pt_2()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.on_surface)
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

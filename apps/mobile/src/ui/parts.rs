//! Pieces the screens share: the theme's colors, avatars and the icons.

use else_wire::bots::Avatar;
use nsh_core::element::{ImageAsset, ImageSrc, asset};
use nsh_core::prelude::*;

pub const ARROW_UP: ImageAsset = asset!("arrow-up.svg");
pub const STOP: ImageAsset = asset!("stop.svg");
pub const PLUS: ImageAsset = asset!("plus.svg");
pub const SERVER: ImageAsset = asset!("server.svg");
pub const BELL_SLASH: ImageAsset = asset!("bell-slash.svg");
pub const CHEVRON_RIGHT: ImageAsset = asset!("chevron-right.svg");
pub const CHEVRON_DOWN: ImageAsset = asset!("chevron-down.svg");
pub const CHECKMARK: ImageAsset = asset!("checkmark.svg");
pub const XMARK_CIRCLE: ImageAsset = asset!("xmark-circle-fill.svg");
pub const MAGNIFYING_GLASS: ImageAsset = asset!("magnifyingglass.svg");
pub const REPLY_ARROW: ImageAsset = asset!("arrowshape-turn-up-left.svg");

/// The disclosure chevron at the end of a row that opens another screen.
pub fn chevron() -> impl IntoElement {
    image(CHEVRON_RIGHT)
        .size(px(13.0))
        .tint_color(colors::secondary())
        .opacity(0.6)
}

/// A small remove button (SF's xmark.circle.fill), named for screen
/// readers by what it removes.
pub fn remove_button(label: impl Into<SharedString>, run: impl Fn() + 'static) -> View {
    view()
        .p_2()
        .role(AccessibilityRole::Button)
        .label(label.into())
        .active(|s| s.opacity(0.5))
        .on_press(run)
        .child(
            image(XMARK_CIRCLE)
                .size(px(18.0))
                .tint_color(colors::secondary()),
        )
}

/// The theme's colors (`theme.json`), light and dark.
pub mod colors {
    use nsh_base::theme;
    use nsh_core::element::AdaptiveColor;

    fn token(name: &str) -> AdaptiveColor {
        theme().color(name).unwrap_or(theme().foreground)
    }

    pub fn background() -> AdaptiveColor {
        theme().background
    }
    pub fn card() -> AdaptiveColor {
        theme().card
    }
    pub fn label() -> AdaptiveColor {
        theme().foreground
    }
    pub fn secondary() -> AdaptiveColor {
        theme().muted_foreground
    }
    pub fn separator() -> AdaptiveColor {
        theme().border
    }
    pub fn tint() -> AdaptiveColor {
        theme().primary
    }
    pub fn on_tint() -> AdaptiveColor {
        theme().primary_foreground
    }
    pub fn destructive() -> AdaptiveColor {
        theme().destructive
    }
    pub fn fill() -> AdaptiveColor {
        theme().muted
    }
    pub fn chat() -> AdaptiveColor {
        token("chat")
    }
    pub fn bubble_owner() -> AdaptiveColor {
        token("bubble-owner")
    }
    pub fn bubble_bot() -> AdaptiveColor {
        token("bubble-bot")
    }
    pub fn warning() -> AdaptiveColor {
        token("warning")
    }
}

/// A bot's avatar: its shape in its color, with two eyes, drawn as the
/// desktop draws it at rest.
pub fn avatar(avatar: impl IntoReactive<Avatar>, size: f32) -> Svg {
    let avatar = avatar.into_reactive();
    svg(move || ImageSrc::svg_markup(&else_native::avatar::markup(avatar.get())))
        .size(px(size))
        .flex_shrink(0.0)
}

/// An inset-grouped section's card, as iOS Settings draws them.
pub fn group() -> View {
    view()
        .mx_4()
        .bg(colors::card())
        .rounded(px(10.0))
        .border_curve(BorderCurve::Continuous)
        .overflow_hidden()
}

/// A section's footnote under its card.
pub fn footnote(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .mx_4()
        .px_4()
        .pt(px(6.0))
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(colors::secondary())
}

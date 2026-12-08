//! Bot avatars: a shape in a color with two eyes, drawn as the desktop
//! draws them at rest, for Rust screens and as `<BotAvatar>` in TSX.

use else_wire::avatar::INK;
use else_wire::bots::{Avatar, AvatarColor, AvatarShape};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

/// The props of [`BotAvatar`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct BotAvatarProps {
    /// The shape, as the server names it (`"star"`); an unknown one draws
    /// the default.
    pub shape: Prop<SharedString>,
    /// The color, as the server names it (`"blue"`).
    pub color: Prop<SharedString>,
    /// Its width and height, in points.
    #[prop(default = 48.0)]
    pub size: Prop<f32>,
}

/// A bot's avatar.
#[component]
pub fn BotAvatar(props: BotAvatarProps) -> impl IntoElement {
    let avatar = move || Avatar {
        shape: parse::<AvatarShape>(&props.shape.get()).unwrap_or(Avatar::default().shape),
        color: parse::<AvatarColor>(&props.color.get()).unwrap_or(Avatar::default().color),
    };
    svg(move || ImageSrc::svg_markup(&markup(avatar())))
        .size(move || px(props.size.get()))
        .flex_shrink(0.0)
}

fn parse<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}

/// The avatar as an SVG in a unit box centered on the origin.
pub fn markup(avatar: Avatar) -> String {
    use std::fmt::Write as _;
    let points = avatar.shape.outline();
    let n = points.len();
    let at = |i: usize| points[i % n];
    // A smooth closed curve through every point (Catmull-Rom as cubic
    // Béziers), the path the desktop fills.
    let mut path = format!("M{:.4} {:.4}", points[0].0, points[0].1);
    for i in 0..n {
        let (p0, p1, p2, p3) = (at(i + n - 1), at(i), at(i + 1), at(i + 2));
        let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
        let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
        let _ = write!(
            path,
            "C{:.4} {:.4} {:.4} {:.4} {:.4} {:.4}",
            c1.0, c1.1, c2.0, c2.1, p2.0, p2.1
        );
    }
    path.push('Z');
    let edge = if avatar.color == AvatarColor::White {
        r##" stroke="#000" stroke-opacity="0.18" stroke-width="0.02""##
    } else {
        ""
    };
    let (w, h) = (0.075_f32, 0.165_f32);
    let spread = 0.08_f32.max(w * 1.15);
    let (ex, ey) = avatar.shape.eyes();
    let eye = |x: f32| {
        format!(
            r##"<rect x="{:.4}" y="{:.4}" width="{w}" height="{h}" rx="{:.4}" fill="#{INK:06x}"/>"##,
            x - w / 2.0,
            ey - h / 2.0,
            w / 2.0
        )
    };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="-0.5 -0.5 1 1"><path d="{path}" fill="#{:06x}"{edge}/>{}{}</svg>"##,
        avatar.color.rgb(),
        eye(ex - spread),
        eye(ex + spread),
    )
}

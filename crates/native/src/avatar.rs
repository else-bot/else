//! Bot avatars: a shape in a color with two eyes, placed in TSX as
//! `<BotAvatar>`. At rest it is drawn as an SVG; a `live` avatar (the
//! desktop's) moves as the GPUI app's does: its eyes follow the pointer
//! over it, it grows and blinks while hovered, and a `working` bot looks
//! around, breathes and has a light tracing its outline.
//!
//! The motion runs on the UI thread: a canvas reads animated values that
//! springs and keyframes move, so no app code runs per frame. The working
//! loop moves only while the avatar's window is focused and on screen, and
//! holds a still pose otherwise; with reduced motion nothing moves.

use std::cell::{Cell, RefCell};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

use else_wire::avatar::INK;
use else_wire::bots::{Avatar, AvatarColor, AvatarShape};
use nsh_core::element::ImageSrc;
use nsh_core::element::desktop::current_window;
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
    /// It moves: follows the pointer, blinks while hovered, and loops while
    /// `working`. Off, it is drawn at rest (pickers, small marks, the phone).
    #[prop(default = false)]
    pub live: Prop<bool>,
    /// The bot is working: a live avatar loops, a still one holds the
    /// working pose.
    #[prop(default = false)]
    pub working: Prop<bool>,
}

/// A bot's avatar.
#[component]
pub fn BotAvatar(props: BotAvatarProps) -> impl IntoElement {
    let avatar = move || Avatar {
        shape: parse::<AvatarShape>(&props.shape.get()).unwrap_or(Avatar::default().shape),
        color: parse::<AvatarColor>(&props.color.get()).unwrap_or(Avatar::default().color),
    };
    if props.live.get_untracked() {
        return live(props, avatar).into_element();
    }
    svg(move || ImageSrc::svg_markup(&markup(avatar())))
        .size(move || px(props.size.get()))
        .flex_shrink(0.0)
        .into_element()
}

fn parse<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}

/// Whether the bot works, and whether its working loop may move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    Idle,
    /// Working, held in the working pose: its window is in the background,
    /// or the owner asked for less motion.
    Still,
    /// Working and moving.
    Looping,
}

impl Work {
    fn of(working: bool, ambient: bool) -> Self {
        match (working, ambient) {
            (false, _) => Self::Idle,
            (true, false) => Self::Still,
            (true, true) => Self::Looping,
        }
    }
}

/// Where the eyes look for a pointer at `(dx, dy)` from the avatar's
/// center: toward it, more the farther it is, and straight ahead past
/// `reach` or right on the center.
fn gaze_toward(dx: f32, dy: f32, size: f32, reach: f32) -> (f32, f32) {
    let distance = (dx * dx + dy * dy).sqrt();
    if distance == 0.0 || distance > reach {
        return (0.0, 0.0);
    }
    let pull = distance / (distance + size * 0.5);
    (dx / distance * pull, dy / distance * pull)
}

/// The wait before the `n`th idle blink while hovered, in milliseconds:
/// 2.2 to 4.6 s, varied so that avatars side by side do not blink together.
fn blink_gap(n: u32) -> u64 {
    2200 + u64::from(n.wrapping_mul(1777) % 2400)
}

/// The first idle blink after the one on entering.
const FIRST_BLINK: Duration = Duration::from_millis(2600);

/// `f` sampled over one turn, for an interpolation of a phase in 0..=1.
fn wave(f: impl Fn(f32) -> f32) -> ([f32; 25], [f32; 25]) {
    let input = std::array::from_fn(|i| i as f32 / 24.0);
    let output = input.map(|t| f(t * TAU));
    (input, output)
}

/// The length of a closed outline in the unit box.
fn perimeter(points: &[(f32, f32)]) -> f32 {
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
        })
        .sum()
}

fn pt(x: f32, y: f32) -> Point<Points> {
    point(px(x), px(y))
}

/// The springs and loops a live avatar draws from.
#[derive(Clone, Copy)]
struct Motion {
    gaze: (AnimatedValue, AnimatedValue),
    hover: AnimatedValue,
    blink: AnimatedValue,
    work: AnimatedValue,
    /// The working loop's phases, each 0..1 per lap: looking around (3.6 s),
    /// breathing (1.8 s), the focus blink (3.8 s) and the outline's light
    /// (1.7 s).
    orbit: AnimatedValue,
    pulse: AnimatedValue,
    focus: AnimatedValue,
    trace: AnimatedValue,
}

const GAZE: Spring = Spring {
    stiffness: 170.0,
    damping: 21.0,
    mass: 1.0,
    velocity: None,
    frame_rate: None,
};
const HOVER: Spring = Spring {
    stiffness: 320.0,
    damping: 16.0,
    ..GAZE
};
const WORK: Spring = Spring {
    stiffness: 170.0,
    damping: 24.0,
    ..GAZE
};

impl Motion {
    fn new() -> Self {
        Self {
            gaze: (animated_value(0.0), animated_value(0.0)),
            hover: animated_value(0.0),
            blink: animated_value(0.0),
            work: animated_value(0.0),
            orbit: animated_value(0.0),
            pulse: animated_value(0.0),
            focus: animated_value(0.0),
            trace: animated_value(0.0),
        }
    }

    fn look(&self, (x, y): (f32, f32)) {
        self.gaze.0.spring(x, GAZE);
        self.gaze.1.spring(y, GAZE);
    }

    fn blink_once(&self) {
        self.blink.keyframes(
            [
                Keyframe::new(0.0),
                Keyframe::new(1.0).ease(Easing::EaseOut),
                Keyframe::new(0.0),
            ],
            KeyframeTiming::new(180.0).easing(Easing::EaseIn),
        );
    }

    /// Eases into or out of the working pose, and runs or holds its loop.
    fn work(&self, work: Work, calm: bool) {
        let target = if work == Work::Idle { 0.0 } else { 1.0 };
        if calm {
            self.work.set(target);
        } else {
            self.work.spring(target, WORK);
        }
        let laps = [
            (self.orbit, 3600.0),
            (self.pulse, 1800.0),
            (self.focus, 3800.0),
            (self.trace, 1700.0),
        ];
        for (phase, ms) in laps {
            match work {
                Work::Looping => {
                    phase.keyframes(
                        [Keyframe::new(0.0), Keyframe::new(1.0)],
                        KeyframeTiming::new(ms)
                            .easing(Easing::Linear)
                            .infinite()
                            .frame_rate(60.0),
                    );
                }
                // The still pose is the loop's start, so a repaint never
                // jumps it to another phase.
                Work::Still | Work::Idle => phase.set(0.0),
            }
        }
    }
}

/// A live avatar: a canvas drawn from [`Motion`], listening to the pointer.
fn live(props: BotAvatarProps, avatar: impl Fn() -> Avatar + 'static) -> impl IntoElement {
    let motion = Motion::new();
    let window = current_window();
    let front = window.clone();
    let ambient = move || {
        !reduce_motion()
            && front
                .state()
                .is_none_or(|state| state.focused && state.visible)
    };
    effect(move || {
        let work = Work::of(props.working.get(), ambient());
        motion.work(work, reduce_motion());
    });
    // Idle blinks while hovered: the timer of the next one, and how many
    // there were, which varies the gaps.
    let blinks: Rc<RefCell<Option<Spawned<()>>>> = Rc::default();
    let count = Rc::new(Cell::new(0_u32));
    fn schedule(
        motion: Motion,
        blinks: Rc<RefCell<Option<Spawned<()>>>>,
        count: Rc<Cell<u32>>,
        wait: Duration,
    ) {
        let next = blinks.clone();
        let timer = set_timeout(wait, move || {
            motion.blink_once();
            count.set(count.get().wrapping_add(1));
            let gap = Duration::from_millis(blink_gap(count.get()));
            schedule(motion, next, count, gap);
        });
        if let Some(old) = blinks.borrow_mut().replace(timer) {
            old.cancel();
        }
    }
    let attending = Rc::new(move || !reduce_motion() && window.state().is_none_or(|s| s.focused));
    let attending_move = attending.clone();
    let (enter_blinks, enter_count) = (blinks.clone(), count.clone());
    let leave_blinks = blinks.clone();
    let size = move || props.size.get();
    canvas(move || paint(avatar(), size(), motion))
        .size(move || px(props.size.get()))
        .flex_shrink(0.0)
        .on_mouse_enter(move |_: &MouseEvent| {
            if !attending() {
                return;
            }
            motion.hover.spring(1.0, HOVER);
            motion.blink_once();
            schedule(
                motion,
                enter_blinks.clone(),
                enter_count.clone(),
                FIRST_BLINK,
            );
        })
        .on_mouse_move(move |event: &MouseEvent| {
            if !attending_move() {
                return;
            }
            let size = size();
            let half = size / 2.0;
            motion.look(gaze_toward(
                event.position.x.0 - half,
                event.position.y.0 - half,
                size,
                (size * 3.0).max(72.0),
            ));
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            motion.hover.spring(0.0, HOVER);
            motion.look((0.0, 0.0));
            if let Some(timer) = leave_blinks.borrow_mut().take() {
                timer.cancel();
            }
        })
}

/// The avatar in a `size` box, posed by `m`, as the GPUI app paints it.
fn paint(avatar: Avatar, size: f32, m: Motion) -> Painter {
    let half = size / 2.0;
    let work = &m.work;
    let rest = work.mul(-1.0).add(1.0);
    let (cos, sin) = (wave(f32::cos), wave(f32::sin));
    let orbit_cos = m.orbit.interpolate(&cos.0, &cos.1);
    let orbit_sin = m.orbit.interpolate(&sin.0, &sin.1);
    let pulse = m.pulse.interpolate(&sin.0, &sin.1);
    // Where it looks: the pointer at rest, around in a slow ellipse while
    // working.
    let gx = m.gaze.0.mul(&rest).add(&orbit_cos.mul(0.42).mul(work));
    let gy = m.gaze.1.mul(&rest).add(&orbit_sin.mul(0.3).mul(work));
    // Bigger while hovered, breathing while working.
    let scale = m
        .hover
        .mul(0.06)
        .add(1.0)
        .mul(&pulse.mul(work).mul(0.015).add(1.0))
        .mul(size);
    let lean = (
        gx.mul(0.025 * size).add(half),
        gy.mul(0.02 * size).add(half),
    );
    let tilt = gx.mul(0.05).add(&orbit_cos.mul(work).mul(0.03));
    // A periodic blink while working, so a focused bot still looks alive.
    let focus_blink = m
        .focus
        .interpolate(&[0.0, 0.085 / 3.8, 0.17 / 3.8, 1.0], &[0.0, 1.0, 0.0, 0.0]);
    let blink = m.blink.add(&focus_blink.mul(work));
    let eye_height = blink
        .mul(-0.95)
        .add(1.0)
        .mul(&work.mul(-0.35).add(1.0))
        .mul(&m.hover.mul(0.06).add(1.0));

    let color = rgb(avatar.color.rgb());
    let shape = avatar.shape.outline();
    let n = shape.len();
    let at = |i: usize| shape[i % n];
    let outline = |p: Painter, grow: f32| {
        let mut p = p.begin_path().move_to(shape[0].0 * grow, shape[0].1 * grow);
        for i in 0..n {
            let (p0, p1, p2, p3) = (at(i + n - 1), at(i), at(i + 1), at(i + 2));
            let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
            let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
            p = p.bezier_curve_to(
                pt(c1.0 * grow, c1.1 * grow),
                pt(c2.0 * grow, c2.1 * grow),
                pt(p2.0 * grow, p2.1 * grow),
            );
        }
        p.close_path()
    };

    let mut p = Painter::new()
        .save()
        .translate(&lean.0, &lean.1)
        .rotate(&tilt)
        .scale(&scale, &scale);
    // The working halo: a soft glow, a faint track and a light tracing the
    // outline once per 1.7 s.
    let length = perimeter(&shape) * 1.26;
    let breathe = pulse.mul(0.15).add(0.35).mul(work);
    p = p
        .save()
        .global_alpha(&breathe)
        .fill_color(color)
        .shadow(color, px(0.4 * size), pt(0.0, 0.0))
        .begin_path()
        .arc(0.0, 0.0, 0.3, 0.0, TAU)
        .fill()
        .restore();
    p = outline(p.save().global_alpha(&work.mul(0.16)), 1.26)
        .stroke_color(color)
        .line_width(0.035)
        .stroke()
        .restore();
    p = outline(p.save().global_alpha(work), 1.26)
        .stroke_color(color)
        .line_width(0.06)
        .line_dash(&[px(length * 0.38), px(length * 0.62)])
        .line_dash_offset(&m.trace.mul(-length))
        .stroke()
        .restore();
    // The body.
    p = outline(p, 1.0).fill_color(color).fill();
    if avatar.color == AvatarColor::White {
        p = p
            .stroke_color(Hsla::black().opacity(0.18))
            .line_width(0.02)
            .stroke();
    }
    // The eyes: they look where it looks, and close to blink.
    let (w, h) = (0.075_f32, 0.165_f32);
    let spread = 0.08_f32.max(w * 1.15);
    let (ex, ey) = avatar.shape.eyes();
    let look = (gx.mul(0.075).add(ex), gy.mul(0.06).add(ey));
    for side in [-1.0, 1.0] {
        p = p
            .save()
            .translate(&look.0.add(side * spread), &look.1)
            .scale(1.0, &eye_height)
            .fill_color(rgb(INK))
            .begin_path()
            .round_rect(
                Bounds::new(
                    pt(-w / 2.0, -h / 2.0),
                    nsh_core::prelude::size(px(w), px(h)),
                ),
                px(w / 2.0),
            )
            .fill()
            .restore();
    }
    p.restore()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eyes_follow_a_near_pointer_and_let_go_far_away() {
        let (x, y) = gaze_toward(40.0, 0.0, 40.0, 160.0);
        assert!((x - 0.6667).abs() < 1e-3, "{x}");
        assert_eq!(y, 0.0);
        assert_eq!(gaze_toward(300.0, 0.0, 40.0, 160.0), (0.0, 0.0));
        assert_eq!(gaze_toward(0.0, 0.0, 40.0, 160.0), (0.0, 0.0));
    }

    #[test]
    fn idle_blinks_come_two_to_five_seconds_apart_and_vary() {
        assert_eq!(blink_gap(1), 3977);
        assert_eq!(blink_gap(2), 3354);
        assert_eq!(blink_gap(3), 2731);
    }

    #[test]
    fn a_working_bot_loops_only_while_its_window_is_in_front() {
        assert_eq!(Work::of(false, true), Work::Idle);
        assert_eq!(Work::of(true, true), Work::Looping);
        assert_eq!(Work::of(true, false), Work::Still);
    }
}

//! Where a swiped list row comes to rest, as iOS lists have it (Mail,
//! Messages): letting go past half of a side's actions leaves them open,
//! a long swipe runs that side's first action.

use nsh_core::prelude::*;

/// The width of each action, in points.
pub const WIDTH: f32 = 76.0;
/// How far past its actions a swipe runs the first one.
const FULL: f32 = 2.4;

/// Where the row rests after a drag that ended at `x`: open on one side,
/// a full swipe that runs that side's first action, or closed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rest {
    Closed,
    Leading,
    Trailing,
    RunLeading,
    RunTrailing,
}

impl Rest {
    /// How TSX names it.
    fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Leading => "leading",
            Self::Trailing => "trailing",
            Self::RunLeading => "run-leading",
            Self::RunTrailing => "run-trailing",
        }
    }
}

/// Where a row with `leading` and `trailing` actions rests after a drag
/// that ended at `x`.
pub fn rest(x: f32, leading: usize, trailing: usize) -> Rest {
    let lead = leading as f32 * WIDTH;
    let trail = trailing as f32 * WIDTH;
    match x {
        x if leading > 0 && x > lead * FULL.max(1.0) => Rest::RunLeading,
        x if trailing > 0 && x < -(trail.max(WIDTH) * FULL) => Rest::RunTrailing,
        x if leading > 0 && x > lead / 2.0 => Rest::Leading,
        x if trailing > 0 && x < -trail / 2.0 => Rest::Trailing,
        _ => Rest::Closed,
    }
}

/// Swipe actions on list rows.
#[module]
pub struct Swipe;

#[module]
impl Swipe {
    /// Where a row with `leading` and `trailing` actions (each 76 points
    /// wide) rests after a drag that ended at `x`: `"closed"`, `"leading"`
    /// or `"trailing"` (that side open), `"run-leading"` or
    /// `"run-trailing"` (closed, running that side's first action).
    pub fn rest(x: f64, leading: f64, trailing: f64, cx: &mut ModuleCx) -> String {
        let _ = cx;
        rest(x as f32, leading as usize, trailing as usize)
            .name()
            .to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_rests_open_past_half_and_runs_the_first_action_when_long() {
        assert_eq!(rest(10.0, 1, 2), Rest::Closed);
        assert_eq!(rest(-80.0, 1, 2), Rest::Trailing);
        assert_eq!(rest(-400.0, 1, 2), Rest::RunTrailing);
        assert_eq!(rest(50.0, 1, 2), Rest::Leading);
        assert_eq!(rest(200.0, 1, 2), Rest::RunLeading);
        assert_eq!(rest(200.0, 0, 2), Rest::Closed, "no leading actions");
    }
}

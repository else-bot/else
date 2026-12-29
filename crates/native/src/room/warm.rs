//! The chats kept open after the desktop switches away from them, and the
//! one the pointer rests on, so showing a bot again draws it at once and
//! catches up live instead of loading it anew. Each warm chat holds a lease
//! of its own; the least recently kept goes beyond [`WARM_CHATS`].

use std::cell::RefCell;
use std::collections::VecDeque;

use uuid::Uuid;

use super::{close, open_read_when_seen};
use crate::scopes::Lease;

/// How many chats a server keeps warm.
const WARM_CHATS: usize = 8;

/// Bots kept warm, the most recently kept first, with what holds them.
#[derive(Debug)]
struct Warm<V> {
    kept: VecDeque<(Uuid, V)>,
    capacity: usize,
}

impl<V> Warm<V> {
    fn new(capacity: usize) -> Self {
        Self {
            kept: VecDeque::new(),
            capacity,
        }
    }

    /// Moves `bot` first; whether it was kept already.
    fn touch(&mut self, bot: Uuid) -> bool {
        let Some(ix) = self.kept.iter().position(|(id, _)| *id == bot) else {
            return false;
        };
        if let Some(entry) = self.kept.remove(ix) {
            self.kept.push_front(entry);
        }
        true
    }

    /// Keeps `bot` first with `held`; what goes beyond capacity.
    fn keep(&mut self, bot: Uuid, held: V) -> Vec<V> {
        self.kept.push_front((bot, held));
        self.kept
            .drain(self.capacity.min(self.kept.len())..)
            .map(|(_, held)| held)
            .collect()
    }

    fn clear(&mut self) -> Vec<V> {
        self.kept.drain(..).map(|(_, held)| held).collect()
    }
}

thread_local! {
    static WARM: RefCell<Warm<Lease>> = RefCell::new(Warm::new(WARM_CHATS));
}

/// Keeps `bot`'s chat open, read by sight, as the most recently used.
pub(crate) fn keep_warm(bot: Uuid) -> Result<(), String> {
    if WARM.with(|warm| warm.borrow_mut().touch(bot)) {
        return Ok(());
    }
    let lease = open_read_when_seen(bot)?;
    let dropped = WARM.with(|warm| warm.borrow_mut().keep(bot, lease));
    for lease in dropped {
        close(lease);
    }
    Ok(())
}

/// Forgets the warm chats, as a switch of servers does; closing every chat
/// closes their leases.
pub(crate) fn forget() {
    WARM.with(|warm| drop(warm.borrow_mut().clear()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bot(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn the_least_recently_kept_goes_beyond_capacity() {
        let mut warm = Warm::new(2);
        assert!(warm.keep(bot(1), "one").is_empty());
        assert!(warm.keep(bot(2), "two").is_empty());
        assert!(warm.touch(bot(1)));
        assert_eq!(warm.keep(bot(3), "three"), ["two"]);
        assert_eq!(warm.clear(), ["three", "one"]);
    }

    #[test]
    fn a_bot_not_kept_is_not_touched() {
        let mut warm: Warm<&str> = Warm::new(2);
        assert!(!warm.touch(bot(1)));
    }
}

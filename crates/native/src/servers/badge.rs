//! The app icon's badge in the macOS Dock and Cmd+Tab switcher: unread
//! replies across every reachable server, with `!` while any of them has a
//! request waiting on the owner or a failed task. A Linux dock shows only
//! the count. A server that does not
//! answer is left out, because its last counts may be stale and the rail
//! already marks it offline.

use super::attention::Attention;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Badge {
    unread: u32,
    waiting: usize,
    failed: u32,
}

impl Badge {
    pub fn of<'a>(servers: impl IntoIterator<Item = &'a Attention>) -> Self {
        servers
            .into_iter()
            .fold(Self::default(), |badge, server| Self {
                unread: badge.unread.saturating_add(server.unread),
                waiting: badge.waiting.saturating_add(server.requests.len()),
                failed: badge.failed.saturating_add(server.failed),
            })
    }

    /// Unread replies across the servers.
    pub fn unread(self) -> u32 {
        self.unread
    }

    /// `None` clears the badge.
    pub fn label(self) -> Option<String> {
        let alert = if self.waiting > 0 || self.failed > 0 {
            "!"
        } else {
            ""
        };
        match self.unread {
            0 => (!alert.is_empty()).then(|| alert.to_owned()),
            unread => Some(format!("{}{alert}", Attention::badge(unread as usize))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::attention::{Ask, Request};
    use super::*;

    fn server(unread: u32, waiting: usize, failed: u32) -> Attention {
        Attention {
            unread,
            unread_bots: unread.min(1),
            failed,
            requests: vec![
                Request {
                    bot: "Writer".into(),
                    ask: Ask::Approval,
                };
                waiting
            ],
        }
    }

    fn label(servers: &[Attention]) -> Option<String> {
        Badge::of(servers).label()
    }

    #[test]
    fn unread_replies_add_up_across_servers() {
        assert_eq!(
            label(&[server(2, 0, 0), server(3, 0, 0)]).as_deref(),
            Some("5")
        );
        assert_eq!(
            label(&[server(60, 0, 0), server(40, 0, 0)]).as_deref(),
            Some("99+")
        );
    }

    #[test]
    fn a_request_or_failure_on_any_server_adds_an_exclamation_mark() {
        assert_eq!(
            label(&[server(3, 0, 0), server(0, 1, 0)]).as_deref(),
            Some("3!")
        );
        assert_eq!(
            label(&[server(0, 0, 0), server(0, 0, 1)]).as_deref(),
            Some("!")
        );
        assert_eq!(label(&[server(120, 2, 0)]).as_deref(), Some("99+!"));
    }

    #[test]
    fn the_linux_count_is_the_uncapped_unread_replies_alone() {
        assert_eq!(
            Badge::of(&[server(120, 2, 0), server(3, 0, 1)]).unread(),
            123
        );
        assert_eq!(Badge::of(&[server(0, 1, 1)]).unread(), 0);
    }

    #[test]
    fn nothing_unread_or_waiting_shows_no_badge() {
        assert_eq!(label(&[server(0, 0, 0), server(0, 0, 0)]), None);
        assert_eq!(label(&[]), None);
    }
}

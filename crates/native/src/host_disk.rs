//! The server's disk against the space it keeps in reserve: the line the
//! conversation shows while it runs low, live. Settings › Computers says
//! more (`settings::computers`).

use else_wire::computers::{HostDisk, HostDiskState};
use nsh_core::prelude::*;

/// What the server last reported of its disk; none when it has no
/// computers or cannot read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerDisk(pub Option<HostDisk>);

/// The connected server's disk, live.
pub fn server_disk() -> Signal<ServerDisk> {
    global::<ServerDisk>()
}

/// The conversation's line while the server's disk is near or below its
/// reserve.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DiskLine {
    pub text: String,
    /// Below the reserve: work only the owner asks for may use computers.
    pub full: bool,
}

fn line(host: &HostDisk) -> Option<DiskLine> {
    let free = (u128::from(host.free_bytes) * 100)
        .checked_div(u128::from(host.total_bytes))
        .unwrap_or(0);
    let room = format!("{free}% free, {}% kept in reserve", host.reserve_percent);
    match host.state {
        HostDiskState::Low => Some(DiskLine {
            text: format!("Server disk is getting full · {room} · bots were asked to clean up"),
            full: false,
        }),
        HostDiskState::Full => Some(DiskLine {
            text: format!(
                "Server disk is almost full · {room} · only your requests can use computers; \
                 free space on the server or ask a bot to delete files"
            ),
            full: true,
        }),
        HostDiskState::Ok | HostDiskState::Unknown => None,
    }
}

/// The line above the composer while the server's disk runs low.
#[module]
pub struct ServerDisks;

#[module]
impl ServerDisks {
    /// What the line says, live; none while there is room.
    pub fn line(_cx: &mut ModuleCx) -> Memo<Option<DiskLine>> {
        computed(|| server_disk().get().0.as_ref().and_then(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_conversation_shows_the_server_disk_while_it_is_low_or_full() {
        let host = |state| HostDisk {
            state,
            free_bytes: 30 << 30,
            total_bytes: 400 << 30,
            reserve_bytes: 40 << 30,
            reserve_percent: 10,
            largest: Vec::new(),
        };
        assert_eq!(line(&host(HostDiskState::Ok)), None);
        assert_eq!(
            line(&host(HostDiskState::Low)),
            Some(DiskLine {
                text: "Server disk is getting full · 7% free, 10% kept in reserve · bots were \
                       asked to clean up"
                    .into(),
                full: false,
            })
        );
        assert_eq!(
            line(&host(HostDiskState::Full)),
            Some(DiskLine {
                text: "Server disk is almost full · 7% free, 10% kept in reserve · only your \
                       requests can use computers; free space on the server or ask a bot to \
                       delete files"
                    .into(),
                full: true,
            })
        );
    }
}

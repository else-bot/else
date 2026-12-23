//! A bot's computer as the details panel's Computer tab shows it: the
//! screen's lifecycle ([`Phase`]), the owner's take-over intent, the
//! keys and buttons held while controlling, and the wording of each state.
//! Every transition is a method here; the driver in [`super`] runs the
//! network and calls them. It holds no network itself, so it is tested
//! with a stand-in stream.

use std::collections::HashMap;

use else_wire::computers::{
    ComputerState, ComputerUpgrade, DesiredState, DesktopMode, RuntimeState,
};
use nsh_core::prelude::*;

use super::input::{self, At, Modifiers, Wheel};
use super::stream::{Command, Commands, Event, Frame, MAX_CLIPBOARD_BYTES, MAX_TEXT_CHARS};

const CARRIED: &str = "Files, projects, browser sign-ins, installed packages, and anything in \
                       /usr/local or /opt carry over. Changes to /etc don't.";

/// Where the screen is. The stream's commands live in the phases that have
/// a stream, so leaving them closes it.
pub enum Phase {
    /// Reading the computer's state, or connected and waiting for the
    /// first frame.
    Loading {
        link: Option<Commands>,
    },
    /// Waking the computer, or connected to it waking.
    Waking {
        link: Option<Commands>,
    },
    /// Frames are coming.
    Live {
        link: Commands,
        mode: Mode,
        /// The guest's cursor while the owner controls it.
        cursor: &'static str,
    },
    Asleep,
    /// The stream or a request failed; why.
    Failed(String),
    /// The server has no desktop access.
    Unavailable,
    /// The computer is being replaced by a newer one.
    Upgrading,
}

/// Who drives a live screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Watching,
    /// Asked the server for `DesktopMode`, not yet acknowledged.
    Switching(DesktopMode),
    Controlling,
}

/// The owner's request to return the computer to its configured memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryReset {
    Idle,
    Running,
    Failed(String),
}

/// What the driver does after reading the computer's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checked {
    /// An upgrade is running: poll until it ends.
    Upgrading,
    Unavailable,
    /// Running: open the stream.
    Running,
    /// Stopped: check again later, or wake it now for a pending take-over.
    Asleep {
        wake: bool,
    },
}

/// Keys and buttons the guest holds down, released together.
#[derive(Debug, Default)]
struct Held {
    keys: HashMap<String, u32>,
    buttons: u8,
    modifiers: Modifiers,
    wheel: Wheel,
}

pub struct Viewer {
    phase: Phase,
    computer: Option<ComputerState>,
    upgrade_refused: Option<String>,
    memory: MemoryReset,
    /// The owner asked to take over before the screen was live.
    control_on_live: bool,
    expanded: bool,
    notice: Option<String>,
    resolution: (u16, u16),
    held: Held,
    /// The host clipboard text the guest last received this control session.
    shared_clipboard: Option<String>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            phase: Phase::Loading { link: None },
            computer: None,
            upgrade_refused: None,
            memory: MemoryReset::Idle,
            control_on_live: false,
            expanded: false,
            notice: None,
            resolution: (0, 0),
            held: Held::default(),
            shared_clipboard: None,
        }
    }
}

impl Viewer {
    pub fn live(&self) -> bool {
        matches!(self.phase, Phase::Live { .. })
    }

    /// The owner drives the guest: expanded, live and acknowledged.
    pub fn controlling(&self) -> bool {
        self.expanded
            && matches!(
                self.phase,
                Phase::Live {
                    mode: Mode::Controlling,
                    ..
                }
            )
    }

    fn link(&self) -> Option<&Commands> {
        match &self.phase {
            Phase::Loading { link } | Phase::Waking { link } => link.as_ref(),
            Phase::Live { link, .. } => Some(link),
            _ => None,
        }
    }

    /// Sends `command`; a full queue fails the screen.
    fn send(&mut self, command: Command) {
        if self.link().is_some_and(|link| !link.send(command)) {
            self.fail("Connection interrupted. Click to reconnect.".into());
        }
    }

    fn clear_input(&mut self) {
        self.held = Held::default();
    }

    /// Lets go of every key and button the guest holds.
    pub fn release(&mut self) {
        self.clear_input();
        self.send(Command::Release);
    }

    /// Starts reading the computer again, or waking it: a new session.
    pub fn begin(&mut self, wake: bool) {
        self.clear_input();
        self.notice = None;
        self.phase = if wake {
            Phase::Waking { link: None }
        } else {
            Phase::Loading { link: None }
        };
    }

    /// The computer's state came; what the driver does next.
    pub fn checked(&mut self, state: ComputerState) -> Checked {
        let upgrading = state.upgrade == Some(ComputerUpgrade::Running);
        let available = state.status.desktop_available;
        let running = state.status.state == RuntimeState::Running
            && state.status.desired_state != DesiredState::Stopped;
        self.computer = Some(state);
        if upgrading {
            self.watch_upgrade();
            return Checked::Upgrading;
        }
        if !available {
            self.phase = Phase::Unavailable;
            return Checked::Unavailable;
        }
        if running {
            return Checked::Running;
        }
        self.phase = Phase::Asleep;
        Checked::Asleep {
            wake: self.control_on_live,
        }
    }

    /// The stream opened, waking the computer when `wake`.
    pub fn connected(&mut self, link: Commands, wake: bool) {
        self.phase = if wake {
            Phase::Waking { link: Some(link) }
        } else {
            Phase::Loading { link: Some(link) }
        };
    }

    /// Applies what the stream reported; a frame to show.
    pub fn event(&mut self, event: Event) -> Option<Frame> {
        match event {
            Event::Size { width, height } => self.resolution = (width, height),
            Event::Frame(frame) => {
                if let Phase::Loading { link } | Phase::Waking { link } = &mut self.phase
                    && let Some(link) = link.take()
                {
                    self.phase = Phase::Live {
                        link,
                        mode: Mode::Watching,
                        cursor: "default",
                    };
                }
                if !self.live() {
                    return None;
                }
                if std::mem::take(&mut self.control_on_live) {
                    self.release();
                    self.request(DesktopMode::Control);
                }
                return Some(frame);
            }
            Event::Mode(acknowledged) => {
                if let Phase::Live { mode, cursor, .. } = &mut self.phase {
                    *mode = match acknowledged {
                        DesktopMode::Control => Mode::Controlling,
                        DesktopMode::Watch => {
                            *cursor = "default";
                            Mode::Watching
                        }
                    };
                }
                self.shared_clipboard = None;
            }
            Event::Cursor(style) => {
                if let Phase::Live { cursor, .. } = &mut self.phase {
                    *cursor = style;
                }
            }
            Event::Asleep => {
                self.clear_input();
                self.phase = Phase::Asleep;
            }
            Event::Notice(message) => {
                self.release();
                if let Phase::Live { mode, .. } = &mut self.phase
                    && let Mode::Switching(_) = mode
                {
                    *mode = Mode::Watching;
                }
                self.notice = Some(crate::session::redact_keys(message));
            }
            Event::Error(error) => self.fail(error),
        }
        None
    }

    /// The stream ended; true when the driver wakes the computer next, for
    /// a take-over asked while it slept.
    pub fn ended(&mut self) -> bool {
        if !matches!(self.phase, Phase::Failed(_) | Phase::Asleep) {
            self.fail("Connection closed. Click to reconnect.".into());
        }
        self.control_on_live && matches!(self.phase, Phase::Asleep)
    }

    /// The screen failed; `error` shows without any owner key, as the
    /// server, a proxy or the stream may quote a request in it.
    pub fn fail(&mut self, error: String) {
        self.notice = None;
        self.clear_input();
        self.phase = Phase::Failed(crate::session::redact_keys(error));
    }

    /// An upgrade runs: the screen waits for it.
    pub fn watch_upgrade(&mut self) {
        self.clear_input();
        self.notice = None;
        self.upgrade_refused = None;
        self.phase = Phase::Upgrading;
        if let Some(computer) = &mut self.computer {
            computer.upgrade = Some(ComputerUpgrade::Running);
        }
    }

    /// The server refused the upgrade; the screen is read again next.
    pub fn refuse_upgrade(&mut self, error: String) {
        self.upgrade_refused = Some(crate::session::redact_keys(error));
        if let Some(computer) = &mut self.computer {
            computer.upgrade = None;
        }
    }

    /// Starts lowering the memory; false while a reset runs.
    pub fn begin_memory_reset(&mut self) -> bool {
        if self.memory == MemoryReset::Running {
            return false;
        }
        self.memory = MemoryReset::Running;
        true
    }

    pub fn end_memory_reset(&mut self, result: Result<(), String>) {
        self.memory = match result {
            Ok(()) => MemoryReset::Idle,
            Err(error) => MemoryReset::Failed(error),
        };
    }

    fn request(&mut self, mode: DesktopMode) {
        if let Phase::Live { mode: current, .. } = &mut self.phase {
            *current = Mode::Switching(mode);
        }
        self.send(Command::Mode { mode });
    }

    /// Watching or taking over from the expanded screen's switch.
    pub fn set_mode(&mut self, mode: DesktopMode) {
        if !self.live() {
            return;
        }
        self.release();
        self.notice = None;
        self.request(mode);
    }

    /// Expands the screen from the panel: false when it is live; true when
    /// the driver wakes the computer (asleep or failed).
    pub fn open(&mut self) -> bool {
        let wake = !self.live();
        self.expanded = true;
        wake
    }

    /// Expands the screen and takes control as soon as it is live; true
    /// when the driver wakes the computer first.
    pub fn take_over(&mut self) -> bool {
        let wake = matches!(self.phase, Phase::Asleep | Phase::Failed(_));
        self.expanded = true;
        match &self.phase {
            Phase::Live {
                mode: Mode::Watching,
                ..
            } => self.set_mode(DesktopMode::Control),
            Phase::Live { .. } => {}
            _ => self.control_on_live = true,
        }
        wake
    }

    /// Back to the panel, watching.
    pub fn collapse(&mut self) {
        self.control_on_live = false;
        self.release();
        // A Control request still in flight would land after this and keep
        // the owner in control, so ask for Watch then too.
        if let Phase::Live { mode, .. } = &self.phase
            && *mode != Mode::Watching
        {
            self.send(Command::Mode {
                mode: DesktopMode::Watch,
            });
            if let Phase::Live { mode, cursor, .. } = &mut self.phase {
                *mode = Mode::Watching;
                *cursor = "default";
            }
        }
        self.expanded = false;
    }

    /// The pointer moved to `(x, y)` in a `width` × `height` view.
    pub fn pointer_move(&mut self, at: At) {
        if !self.controlling() {
            return;
        }
        if let Some((gx, gy)) = at.pixel(self.resolution)
            && let Some(link) = self.link()
        {
            link.move_pointer(gx, gy, self.held.buttons);
        }
    }

    /// `button` went down or up at `(x, y)`; a release outside the screen
    /// lets go of everything.
    pub fn pointer_button(&mut self, button: &str, down: bool, at: At, modifiers: Modifiers) {
        if !self.controlling() {
            return;
        }
        let mask = input::button_mask(button);
        let Some((gx, gy)) = at.pixel(self.resolution) else {
            if !down {
                self.release();
            }
            return;
        };
        self.sync_modifiers(modifiers);
        let buttons = if down {
            self.held.buttons | mask
        } else {
            self.held.buttons & !mask
        };
        self.held.buttons = buttons;
        self.send(Command::Pointer {
            x: gx,
            y: gy,
            buttons,
        });
    }

    /// A middle click at `at`, which pastes in many Linux apps: the guest
    /// gets the host clipboard's `text` first, as [`Self::paste`] does.
    pub fn middle_click(&mut self, at: At, modifiers: Modifiers, text: &str) {
        if !self.controlling() || at.pixel(self.resolution).is_none() || !self.share_clipboard(text)
        {
            return;
        }
        self.pointer_button("middle", true, at, modifiers);
        self.pointer_button("middle", false, at, modifiers);
    }

    /// The wheel moved over `(x, y)`: each notch is a click of buttons 4-7.
    pub fn wheel(&mut self, at: At, (dx, dy): (f64, f64), lines: bool) {
        if !self.controlling() {
            return;
        }
        let Some((gx, gy)) = at.pixel(self.resolution) else {
            return;
        };
        let (nx, ny) = self.held.wheel.notches(dx, dy, lines);
        let buttons = self.held.buttons;
        for (count, vertical) in [(ny, true), (nx, false)] {
            let mask = input::notch_mask(vertical, count > 0);
            for _ in 0..count.abs() {
                self.send(Command::Pointer {
                    x: gx,
                    y: gy,
                    buttons: buttons | mask,
                });
                self.send(Command::Pointer {
                    x: gx,
                    y: gy,
                    buttons,
                });
            }
        }
    }

    fn sync_modifiers(&mut self, next: Modifiers) {
        for ((key, before), (_, after)) in self.held.modifiers.keys().into_iter().zip(next.keys()) {
            if before != after {
                self.send(Command::Key { key, down: after });
            }
        }
        self.held.modifiers = next;
    }

    /// A key went down or up. `id` names the physical key (its code, or its
    /// name), so its release finds the keysym its press sent.
    pub fn key(&mut self, id: &str, key: &str, down: bool, modifiers: Modifiers) {
        if !self.controlling() {
            return;
        }
        self.sync_modifiers(modifiers);
        let keysym = if down {
            let Some(keysym) = input::keysym(key, modifiers) else {
                return;
            };
            self.held.keys.insert(id.to_owned(), keysym);
            keysym
        } else {
            let Some(keysym) = self.held.keys.remove(id) else {
                return;
            };
            keysym
        };
        self.send(Command::Key { key: keysym, down });
    }

    /// Types `text`, which an input method committed or a key typed. The
    /// modifiers held to type it (Shift, Option) are let go first: the text
    /// already carries what they do.
    pub fn type_text(&mut self, text: &str) {
        if !self.controlling() || text.is_empty() {
            return;
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            self.notice = Some(format!(
                "Text longer than {MAX_TEXT_CHARS} characters was not typed."
            ));
            return;
        }
        self.sync_modifiers(Modifiers::default());
        self.send(Command::Text(text.to_owned()));
    }

    /// Gives the guest the host clipboard's `text` when it changed since the
    /// guest last received it, so text copied inside the guest stays until
    /// something new is copied on the host. False when it is too long, so a
    /// paste does not insert the guest's older text instead.
    pub fn share_clipboard(&mut self, text: &str) -> bool {
        if !self.controlling() || text.is_empty() || self.shared_clipboard.as_deref() == Some(text)
        {
            return true;
        }
        if text.len() > MAX_CLIPBOARD_BYTES {
            self.notice =
                Some("The clipboard holds more text than the desktop takes (256 KB).".into());
            return false;
        }
        self.send(Command::Clipboard {
            text: text.to_owned(),
        });
        self.shared_clipboard = Some(text.to_owned());
        true
    }

    /// A paste chord: shares `text` (the host clipboard), then pastes it in
    /// the guest; a Mac's Cmd+V as the guest's Ctrl+V.
    pub fn paste(&mut self, id: &str, key: &str, modifiers: Modifiers, text: &str, mac: bool) {
        if !self.controlling() || !self.share_clipboard(text) {
            return;
        }
        if mac && modifiers.platform && !modifiers.control {
            self.sync_modifiers(modifiers);
            for (key, down) in input::mac_paste() {
                self.send(Command::Key { key, down });
            }
            return;
        }
        self.key(id, key, true, modifiers);
    }

    /// What TSX shows.
    pub fn state(&self) -> ComputerView {
        let (screen, title, hint) = match &self.phase {
            Phase::Loading { .. } => ("loading", "Checking computer…".to_owned(), ""),
            Phase::Asleep => (
                "asleep",
                "Computer is asleep".to_owned(),
                "Click to wake up",
            ),
            Phase::Waking { .. } => (
                "waking",
                "Waking up…".to_owned(),
                "Your desktop will appear here",
            ),
            Phase::Failed(error) if self.expanded => {
                ("failed", error.clone(), "Click to try again")
            }
            Phase::Failed(_) => (
                "failed",
                "Connection interrupted".to_owned(),
                "Click to try again",
            ),
            Phase::Unavailable => (
                "unavailable",
                "Computer unavailable".to_owned(),
                "Desktop access is not enabled on this server",
            ),
            Phase::Live { .. } => ("live", "Connecting…".to_owned(), ""),
            Phase::Upgrading => (
                "upgrading",
                "Upgrading computer…".to_owned(),
                "This takes a few minutes",
            ),
        };
        let (mode, switching, cursor) = match &self.phase {
            Phase::Live { mode, cursor, .. } => match mode {
                Mode::Watching => ("watch", false, "default"),
                Mode::Switching(DesktopMode::Watch) => ("watch", true, "default"),
                Mode::Switching(DesktopMode::Control) => ("watch", true, "default"),
                Mode::Controlling => ("control", false, *cursor),
            },
            _ => ("watch", false, "default"),
        };
        let controlling = self.controlling();
        ComputerView {
            screen: screen.into(),
            title,
            hint: hint.into(),
            error: match &self.phase {
                Phase::Failed(error) => Some(error.clone()),
                _ => None,
            },
            expanded: self.expanded,
            mode: mode.into(),
            switching,
            controlling,
            locked: switching || !self.live(),
            cursor: if controlling {
                cursor.into()
            } else {
                "default".into()
            },
            mode_note: if mode == "control" {
                "You control this computer".into()
            } else {
                "Your input stays on this device".into()
            },
            take_over_label: if switching {
                "Switching…".into()
            } else {
                "Take over".into()
            },
            notice: self.notice.clone(),
            clickable: matches!(self.phase, Phase::Asleep | Phase::Failed(_))
                || (!self.expanded && self.live()),
            width: u32::from(self.resolution.0),
            height: u32::from(self.resolution.1),
            upgrade: self.upgrade_note(),
            memory: self.memory_note(),
        }
    }

    fn upgrade_note(&self) -> Option<Note> {
        let computer = self.computer.as_ref()?;
        let note = |message: String, tone: &str, action: Option<&str>| {
            Some(Note {
                message,
                tone: tone.into(),
                action: action.map(str::to_owned),
                busy: false,
            })
        };
        let (message, failed) = match (&computer.upgrade, &self.upgrade_refused) {
            (Some(ComputerUpgrade::Unknown), _) => return None,
            (Some(ComputerUpgrade::Queued { position }), _) => {
                return note(
                    format!("Computer upgrade queued at position {position}."),
                    "muted",
                    None,
                );
            }
            (Some(ComputerUpgrade::Waiting { reason }), _) => {
                return note(format!("Waiting to upgrade: {reason}"), "warning", None);
            }
            (Some(ComputerUpgrade::Running), _) => {
                return note(
                    format!(
                        "Upgrading to the latest computer. This takes a few minutes. {CARRIED}"
                    ),
                    "muted",
                    None,
                );
            }
            (
                Some(ComputerUpgrade::Completed {
                    unrestored_packages,
                }),
                _,
            ) if !computer.outdated() => {
                if unrestored_packages.is_empty() {
                    return None;
                }
                return note(
                    format!(
                        "Upgraded, but these packages couldn't be installed again: {}. \
                         The bot can install them again itself.",
                        unrestored_packages.join(", ")
                    ),
                    "warning",
                    None,
                );
            }
            _ if !computer.outdated() => return None,
            (_, Some(refused)) => (refused.clone(), true),
            (Some(ComputerUpgrade::Failed { error }), None) => {
                (format!("Upgrade failed: {error}"), true)
            }
            (None | Some(ComputerUpgrade::Completed { .. }), None) => (
                format!(
                    "A newer computer is available. {CARRIED} \
                     The bot can't use its computer while it upgrades."
                ),
                false,
            ),
        };
        if failed {
            note(message, "danger", Some("Try upgrading again"))
        } else {
            note(message, "muted", Some("Upgrade computer"))
        }
    }

    fn memory_note(&self) -> Option<Note> {
        let (memory, default) = self.computer.as_ref()?.raised_memory()?;
        let (message, tone) = match &self.memory {
            MemoryReset::Failed(error) => (format!("Couldn't lower its memory: {error}"), "danger"),
            _ => (
                format!(
                    "You raised this computer's memory to {}. Lowering it to {} restarts the \
                     computer: running jobs stop, files stay.",
                    gib(memory),
                    gib(default)
                ),
                "muted",
            ),
        };
        let busy = self.memory == MemoryReset::Running;
        Some(Note {
            message,
            tone: tone.into(),
            action: Some(if busy {
                "Lowering memory…".to_owned()
            } else {
                format!("Lower to {}", gib(default))
            }),
            busy,
        })
    }
}

/// `mib` as GiB: `4 GiB`, `1.5 GiB`.
pub fn gib(mib: u32) -> String {
    if mib.is_multiple_of(1024) {
        format!("{} GiB", mib / 1024)
    } else {
        format!("{:.1} GiB", f64::from(mib) / 1024.0)
    }
}

/// A line under the screen: an upgrade's or the memory's, with its button.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Note {
    pub message: String,
    /// `"muted"`, `"warning"` or `"danger"`.
    pub tone: String,
    /// Its button's label, when it has one.
    pub action: Option<String>,
    /// Its request is under way.
    pub busy: bool,
}

/// The Computer tab, and the expanded screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ComputerView {
    /// `"loading"`, `"asleep"`, `"waking"`, `"live"`, `"failed"`,
    /// `"unavailable"` or `"upgrading"`.
    pub screen: String,
    /// What the screen says without a frame.
    pub title: String,
    /// The line under it.
    pub hint: String,
    /// Why it failed.
    pub error: Option<String>,
    /// The screen fills the window.
    pub expanded: bool,
    /// `"watch"` or `"control"`, as the server acknowledged.
    pub mode: String,
    /// A change of mode waits for the server.
    pub switching: bool,
    /// Input goes to the guest.
    pub controlling: bool,
    /// The Watching / Take over switch is disabled.
    pub locked: bool,
    /// The pointer over the screen: the guest's cursor while controlling.
    pub cursor: String,
    /// Under the switch.
    pub mode_note: String,
    /// The Take over segment's label.
    pub take_over_label: String,
    /// A refusal to show in red (control in use, clipboard too large).
    pub notice: Option<String>,
    /// A click on the screen wakes, retries or opens it.
    pub clickable: bool,
    /// The guest screen's size in pixels; 0 before it is known.
    pub width: u32,
    pub height: u32,
    pub upgrade: Option<Note>,
    pub memory: Option<Note>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn state(json: serde_json::Value) -> ComputerState {
        serde_json::from_value(json).unwrap()
    }

    fn running() -> ComputerState {
        state(serde_json::json!({
            "bot_id": null, "state": "running", "desired_state": "auto",
            "desktop_available": true, "default_memory_mib": 4096,
            "runtime_name": null, "cpus": 2, "active_leases": 0,
            "last_used_at": null, "last_error": null,
            "image": "else-guest:3", "latest_image": "else-guest:3", "memory_mib": 4096
        }))
    }

    fn frame() -> Event {
        Event::Frame(Frame {
            width: 1,
            height: 1,
            pixels: Arc::from(vec![0u8; 4]),
        })
    }

    /// A live viewer and what it sent.
    fn live() -> (Viewer, tokio::sync::mpsc::Receiver<(u64, Command)>) {
        let (link, sent) = Commands::detached();
        let mut viewer = Viewer::default();
        viewer.begin(false);
        assert_eq!(viewer.checked(running()), Checked::Running);
        viewer.connected(link, false);
        viewer.event(Event::Size {
            width: 1280,
            height: 800,
        });
        assert!(viewer.event(frame()).is_some());
        (viewer, sent)
    }

    fn drain(sent: &mut tokio::sync::mpsc::Receiver<(u64, Command)>) -> Vec<Command> {
        std::iter::from_fn(|| sent.try_recv().ok().map(|(_, command)| command)).collect()
    }

    fn at(width: f64, height: f64, x: f64, y: f64) -> At {
        At {
            width,
            height,
            x,
            y,
        }
    }

    const NONE: Modifiers = Modifiers {
        control: false,
        shift: false,
        alt: false,
        platform: false,
    };

    #[test]
    fn the_screen_goes_from_loading_to_live_on_its_first_frame() {
        let (link, _sent) = Commands::detached();
        let mut viewer = Viewer::default();
        assert_eq!(viewer.state().screen, "loading");
        assert_eq!(viewer.checked(running()), Checked::Running);
        viewer.connected(link, false);
        assert_eq!(viewer.state().title, "Checking computer…");
        viewer.event(Event::Size {
            width: 2,
            height: 1,
        });
        assert!(viewer.event(frame()).is_some());
        let state = viewer.state();
        assert_eq!(
            (state.screen.as_str(), state.width, state.height),
            ("live", 2, 1)
        );
        assert_eq!(state.mode_note, "Your input stays on this device");
    }

    #[test]
    fn a_stopped_computer_sleeps_and_a_wake_waits_for_frames() {
        let mut viewer = Viewer::default();
        let mut stopped = running();
        stopped.status.state = RuntimeState::Stopped;
        assert_eq!(viewer.checked(stopped), Checked::Asleep { wake: false });
        assert_eq!(
            (viewer.state().title.as_str(), viewer.state().hint.as_str()),
            ("Computer is asleep", "Click to wake up")
        );
        assert!(viewer.state().clickable);
        viewer.begin(true);
        assert_eq!(viewer.state().title, "Waking up…");
        let (link, _sent) = Commands::detached();
        viewer.connected(link, true);
        assert_eq!(viewer.state().screen, "waking");
        assert!(viewer.event(frame()).is_some());
        assert!(viewer.live());
    }

    #[test]
    fn a_server_without_desktops_is_unavailable_and_an_upgrade_waits() {
        let mut viewer = Viewer::default();
        let mut off = running();
        off.status.desktop_available = false;
        assert_eq!(viewer.checked(off), Checked::Unavailable);
        assert_eq!(
            viewer.state().hint,
            "Desktop access is not enabled on this server"
        );
        let mut upgrading = running();
        upgrading.upgrade = Some(ComputerUpgrade::Running);
        assert_eq!(viewer.checked(upgrading), Checked::Upgrading);
        let state = viewer.state();
        assert_eq!(
            (state.screen.as_str(), state.title.as_str()),
            ("upgrading", "Upgrading computer…")
        );
        assert!(
            state
                .upgrade
                .unwrap()
                .message
                .starts_with("Upgrading to the latest computer.")
        );
    }

    #[test]
    fn taking_over_asks_for_control_and_input_flows_only_once_acknowledged() {
        let (mut viewer, mut sent) = live();
        assert!(!viewer.take_over());
        assert!(viewer.state().switching);
        assert_eq!(viewer.state().take_over_label, "Switching…");
        // Not acknowledged yet: keys stay here.
        viewer.key("KeyA", "a", true, NONE);
        assert_eq!(
            drain(&mut sent),
            [
                Command::Release,
                Command::Mode {
                    mode: DesktopMode::Control
                }
            ]
        );
        viewer.event(Event::Mode(DesktopMode::Control));
        viewer.event(Event::Cursor("text"));
        let state = viewer.state();
        assert!(state.controlling);
        assert_eq!(
            (state.cursor.as_str(), state.mode_note.as_str()),
            ("text", "You control this computer")
        );
        viewer.key("KeyA", "a", true, NONE);
        viewer.key("KeyA", "a", false, NONE);
        // A release with no press sends nothing.
        viewer.key("KeyB", "b", false, NONE);
        assert_eq!(
            drain(&mut sent),
            [
                Command::Key {
                    key: 0x61,
                    down: true
                },
                Command::Key {
                    key: 0x61,
                    down: false
                }
            ]
        );
    }

    #[test]
    fn a_take_over_while_asleep_wakes_and_takes_control_on_the_first_frame() {
        let mut viewer = Viewer::default();
        let mut stopped = running();
        stopped.status.state = RuntimeState::Stopped;
        viewer.checked(stopped.clone());
        assert!(viewer.take_over(), "an asleep computer wakes");
        viewer.begin(true);
        let (link, mut sent) = Commands::detached();
        viewer.connected(link, true);
        viewer.event(frame());
        assert_eq!(
            drain(&mut sent),
            [
                Command::Release,
                Command::Mode {
                    mode: DesktopMode::Control
                }
            ]
        );
        // Asleep again with the take-over pending: the stream's end wakes it.
        let mut viewer = Viewer::default();
        assert!(!viewer.take_over(), "a loading computer is not woken yet");
        assert_eq!(viewer.checked(stopped), Checked::Asleep { wake: true });
    }

    #[test]
    fn collapsing_hands_control_back_even_while_a_switch_is_pending() {
        let (mut viewer, mut sent) = live();
        viewer.take_over();
        drain(&mut sent);
        viewer.collapse();
        assert_eq!(
            drain(&mut sent),
            [
                Command::Release,
                Command::Mode {
                    mode: DesktopMode::Watch
                }
            ]
        );
        let state = viewer.state();
        assert!(!state.expanded && !state.controlling && !state.switching);
        // Watching already: collapsing sends no mode.
        viewer.collapse();
        assert_eq!(drain(&mut sent), [Command::Release]);
    }

    #[test]
    fn a_refused_take_over_keeps_watching_with_a_notice() {
        let (mut viewer, mut sent) = live();
        viewer.take_over();
        viewer.event(Event::Notice("Someone else has control.".into()));
        let state = viewer.state();
        assert_eq!(state.notice.as_deref(), Some("Someone else has control."));
        assert!(!state.switching && !state.controlling && state.screen == "live");
        // Choosing a mode again clears it.
        viewer.set_mode(DesktopMode::Control);
        assert_eq!(viewer.state().notice, None);
        drain(&mut sent);
    }

    #[test]
    fn modifiers_buttons_and_the_wheel_reach_the_guest_while_controlling() {
        let (mut viewer, mut sent) = live();
        viewer.take_over();
        viewer.event(Event::Mode(DesktopMode::Control));
        drain(&mut sent);
        let shift = Modifiers {
            shift: true,
            ..NONE
        };
        // An 800 × 500 view shows the 1280 × 800 screen exactly.
        viewer.pointer_button("left", true, at(800., 500., 400., 250.), shift);
        viewer.pointer_button("left", false, at(800., 500., 400., 250.), NONE);
        viewer.wheel(at(800., 500., 0., 0.), (0., -1.), true);
        assert_eq!(
            drain(&mut sent),
            [
                Command::Key {
                    key: 0xffe1,
                    down: true
                },
                Command::Pointer {
                    x: 640,
                    y: 400,
                    buttons: 1
                },
                Command::Key {
                    key: 0xffe1,
                    down: false
                },
                Command::Pointer {
                    x: 640,
                    y: 400,
                    buttons: 0
                },
                Command::Pointer {
                    x: 0,
                    y: 0,
                    buttons: 8
                },
                Command::Pointer {
                    x: 0,
                    y: 0,
                    buttons: 0
                },
            ]
        );
        // A release in the margins lets go of everything.
        viewer.pointer_button("left", false, at(800., 800., 400., 10.), NONE);
        assert_eq!(drain(&mut sent), [Command::Release]);
    }

    #[test]
    fn typed_text_lets_go_of_its_modifiers_and_a_huge_one_is_refused() {
        let (mut viewer, mut sent) = live();
        viewer.type_text("ignored while watching");
        assert!(drain(&mut sent).is_empty());
        viewer.take_over();
        viewer.event(Event::Mode(DesktopMode::Control));
        drain(&mut sent);
        let shift = Modifiers {
            shift: true,
            ..NONE
        };
        viewer.key("ShiftLeft", "Shift", true, shift);
        viewer.type_text("É漢");
        let shift_key = |down| Command::Key { key: 0xffe1, down };
        assert_eq!(
            drain(&mut sent),
            [
                shift_key(true),
                shift_key(false),
                Command::Text("É漢".into())
            ]
        );
        viewer.type_text(&"a".repeat(4097));
        assert!(drain(&mut sent).is_empty());
        assert_eq!(
            viewer.state().notice.as_deref(),
            Some("Text longer than 4096 characters was not typed.")
        );
    }

    #[test]
    fn a_middle_click_shares_the_clipboard_before_it_presses() {
        let (mut viewer, mut sent) = live();
        viewer.take_over();
        viewer.event(Event::Mode(DesktopMode::Control));
        drain(&mut sent);
        let center = at(100., 100., 50., 50.);
        viewer.middle_click(center, NONE, "copied");
        let commands = drain(&mut sent);
        let [clipboard, down, up] = &commands[..] else {
            panic!("three commands: {commands:?}");
        };
        assert_eq!(
            clipboard,
            &Command::Clipboard {
                text: "copied".into()
            }
        );
        assert!(matches!(down, Command::Pointer { buttons: 2, .. }));
        assert!(matches!(up, Command::Pointer { buttons: 0, .. }));
        viewer.middle_click(center, NONE, &"a".repeat(MAX_CLIPBOARD_BYTES + 1));
        assert!(drain(&mut sent).is_empty(), "older text is not pasted");
    }

    #[test]
    fn the_clipboard_goes_once_per_change_and_a_mac_paste_is_ctrl_v() {
        let (mut viewer, mut sent) = live();
        viewer.take_over();
        viewer.event(Event::Mode(DesktopMode::Control));
        drain(&mut sent);
        let command = Modifiers {
            platform: true,
            ..NONE
        };
        viewer.paste("KeyV", "v", command, "copied", true);
        viewer.paste("KeyV", "v", command, "copied", true);
        let sent = drain(&mut sent);
        // The second paste of the same text shares nothing again.
        assert_eq!(sent.len(), 14);
        assert_eq!(
            sent[0],
            Command::Clipboard {
                text: "copied".into()
            }
        );
        assert_eq!(
            sent[1],
            Command::Key {
                key: 0xffeb,
                down: true
            }
        );
        assert_eq!(
            sent[2..8],
            [
                Command::Key {
                    key: 0xffeb,
                    down: false
                },
                Command::Key {
                    key: 0xffe3,
                    down: true
                },
                Command::Key {
                    key: 0x76,
                    down: true
                },
                Command::Key {
                    key: 0x76,
                    down: false
                },
                Command::Key {
                    key: 0xffe3,
                    down: false
                },
                Command::Key {
                    key: 0xffeb,
                    down: true
                },
            ]
        );
        assert!(!viewer.share_clipboard(&"x".repeat(MAX_CLIPBOARD_BYTES + 1)));
        assert_eq!(
            viewer.state().notice.as_deref(),
            Some("The clipboard holds more text than the desktop takes (256 KB).")
        );
    }

    #[test]
    fn a_closed_stream_fails_and_a_full_queue_interrupts() {
        let (mut viewer, _sent) = live();
        assert!(!viewer.ended());
        let state = viewer.state();
        assert_eq!(
            (state.title.as_str(), state.hint.as_str()),
            ("Connection interrupted", "Click to try again")
        );
        viewer.open();
        assert_eq!(
            viewer.state().title,
            "Connection closed. Click to reconnect."
        );

        let (link, sent) = Commands::detached_with_capacity(1);
        let mut viewer = Viewer::default();
        viewer.checked(running());
        viewer.connected(link, false);
        viewer.event(frame());
        viewer.release();
        viewer.release();
        assert_eq!(
            viewer.state().error.as_deref(),
            Some("Connection interrupted. Click to reconnect.")
        );
        drop(sent);
    }

    #[test]
    fn a_stream_error_shows_without_the_owner_key() {
        let key = "s".repeat(43);
        crate::session::remember_key(
            &crate::server::Profile::parse("https://stream.example", &key).unwrap(),
        );
        let (mut viewer, _sent) = live();
        viewer.open();
        viewer.event(Event::Error(format!("401 for Bearer {key}")));
        let state = viewer.state();
        assert_eq!(state.title, "401 for Bearer <owner key>");
        assert_eq!(state.error.as_deref(), Some("401 for Bearer <owner key>"));
    }

    #[test]
    fn upgrades_and_raised_memory_read_as_the_desktop_words_them() {
        let mut viewer = Viewer::default();
        let mut outdated = running();
        outdated.latest_image = Some("else-guest:4".into());
        outdated.memory_mib = Some(6144);
        viewer.checked(outdated.clone());
        let upgrade = viewer.state().upgrade.unwrap();
        assert!(
            upgrade
                .message
                .starts_with("A newer computer is available. Files, projects")
        );
        assert_eq!(upgrade.action.as_deref(), Some("Upgrade computer"));
        viewer.refuse_upgrade("Upgrades are paused.".into());
        let upgrade = viewer.state().upgrade.unwrap();
        assert_eq!(
            (
                upgrade.message.as_str(),
                upgrade.tone.as_str(),
                upgrade.action.as_deref()
            ),
            (
                "Upgrades are paused.",
                "danger",
                Some("Try upgrading again")
            )
        );
        let memory = viewer.state().memory.unwrap();
        assert_eq!(
            memory.message,
            "You raised this computer's memory to 6 GiB. Lowering it to 4 GiB restarts the computer: running jobs stop, files stay."
        );
        assert_eq!(memory.action.as_deref(), Some("Lower to 4 GiB"));
        assert!(viewer.begin_memory_reset());
        assert!(!viewer.begin_memory_reset(), "one reset at a time");
        assert_eq!(
            viewer.state().memory.unwrap().action.as_deref(),
            Some("Lowering memory…")
        );
        viewer.end_memory_reset(Err("The computer is busy.".into()));
        assert_eq!(
            viewer.state().memory.unwrap().message,
            "Couldn't lower its memory: The computer is busy."
        );
        outdated.upgrade = Some(ComputerUpgrade::Queued { position: 2 });
        viewer.checked(outdated);
        assert_eq!(
            viewer.state().upgrade.unwrap().message,
            "Computer upgrade queued at position 2."
        );
        assert_eq!(
            (gib(4096), gib(1536)),
            ("4 GiB".to_owned(), "1.5 GiB".to_owned())
        );
    }
}

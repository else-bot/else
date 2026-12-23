//! A bot's computer for TSX: the details panel's Computer tab and its
//! expanded screen (`Computer`, `<ComputerScreen>`), and the bar a bot's
//! take-over request puts above the composer. One driver per open bot runs
//! the network: it reads the computer's state, opens the desktop stream and
//! feeds [`viewer::Viewer`], which owns every transition.
//!
//! Frames stay in Rust: the stream decodes each PNG to RGBA on the network
//! runtime, and `<ComputerScreen>` draws the newest as an
//! `ImageSrc::rgba`, which the macOS backend shows without encoding it
//! again. TSX only sees the screen's state, which changes with the mode
//! and the phase, not with each frame.

pub mod input;
pub mod stream;
pub mod viewer;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use else_client::api::{Client, ClientError, HandoffAction};
use else_wire::computers::{ComputerUpgrade, DesktopMode, HandoffStatus};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::ids::parse_id;
use crate::scopes::{Lease, Registry as _, Scopes};
use crate::session;
use input::{At, Modifiers};
use viewer::{Checked, ComputerView, Viewer};

/// The newest frame of each open screen.
#[derive(Clone, Default, PartialEq)]
struct Frames(HashMap<Uuid, ImageSrc>);

fn frames() -> Signal<Frames> {
    global::<Frames>()
}

/// What a session does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Read the computer's state, then stream or sleep.
    Check,
    /// Asleep: read its state again in a while, still showing it asleep.
    Poll,
    /// Stream the running desktop.
    Stream,
    /// Resume it, then stream with wake.
    Wake,
    /// Ask for an upgrade, then wait for it.
    StartUpgrade,
    /// Poll until the running upgrade ends.
    WatchUpgrade,
    Done,
}

/// How often an asleep computer is read again.
const POLL: Duration = Duration::from_secs(3);

impl Step {
    /// What follows reading the computer's state.
    fn after(checked: Checked) -> Self {
        match checked {
            Checked::Upgrading => Self::WatchUpgrade,
            Checked::Unavailable => Self::Done,
            Checked::Running => Self::Stream,
            Checked::Asleep { wake: true } => Self::Wake,
            Checked::Asleep { wake: false } => Self::Poll,
        }
    }

    /// What the screen shows as the step starts. A poll keeps the asleep
    /// screen, as the GPUI app does, instead of flashing "Checking".
    fn prepare(self, viewer: &mut Viewer) {
        match self {
            Self::Check => viewer.begin(false),
            Self::Wake => viewer.begin(true),
            Self::StartUpgrade => {
                viewer.release();
                viewer.watch_upgrade();
            }
            Self::Poll | Self::Stream | Self::WatchUpgrade | Self::Done => {}
        }
    }
}

struct Driver {
    bot: Uuid,
    client: Arc<Client>,
    owner: Owner,
    viewer: RefCell<Viewer>,
    view: Signal<ComputerView>,
    session: RefCell<Option<Spawned<()>>>,
    generation: Cell<u64>,
}

impl Driver {
    /// Changes the viewer, then shows the result.
    fn change<R>(&self, f: impl FnOnce(&mut Viewer) -> R) -> R {
        let result = f(&mut self.viewer.borrow_mut());
        self.publish();
        result
    }

    fn publish(&self) {
        let viewer = self.viewer.borrow();
        let state = viewer.state();
        let live = viewer.live();
        drop(viewer);
        if self.view.try_get().as_ref() != Some(&state) {
            self.view.try_set(state);
        }
        if !live && frames().with_untracked(|f| f.0.contains_key(&self.bot)) {
            frames().update(|f| {
                f.0.remove(&self.bot);
            });
        }
    }

    /// Changes the viewer for session `generation`'s answer, unless a newer
    /// session started meanwhile: a stale answer lands nowhere.
    fn land<R>(&self, generation: u64, f: impl FnOnce(&mut Viewer) -> R) -> Option<R> {
        (self.generation.get() == generation).then(|| self.change(f))
    }

    fn show(&self, frame: stream::Frame) {
        let src = ImageSrc::rgba(frame.width, frame.height, frame.pixels);
        frames().update(|f| {
            f.0.insert(self.bot, src);
        });
    }

    /// Starts a new session at `step`, ending the one before.
    fn start(self: &Rc<Self>, step: Step) {
        if let Some(old) = self.session.borrow_mut().take() {
            old.cancel();
        }
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.prepare(step);
        let this = self.clone();
        let task = self.owner.run(|| {
            spawn(async move {
                let mut step = step;
                while step != Step::Done {
                    step = this.step(generation, step).await;
                    if this.generation.get() != generation {
                        return;
                    }
                    this.prepare(step);
                }
            })
        });
        *self.session.borrow_mut() = Some(task);
    }

    fn prepare(&self, step: Step) {
        self.change(|v| step.prepare(v));
    }

    /// Reads the computer's state for session `generation`; the step after.
    async fn check(&self, generation: u64) -> Step {
        let result = self.client.clone().computer(self.bot).await;
        let landed = self.land(generation, |v| match result {
            Ok(state) => Step::after(v.checked(state)),
            Err(error) => {
                v.fail(error.to_string());
                Step::Done
            }
        });
        landed.unwrap_or(Step::Done)
    }

    async fn step(&self, generation: u64, step: Step) -> Step {
        match step {
            Step::Check => self.check(generation).await,
            Step::Poll => {
                timer(POLL).await;
                self.check(generation).await
            }
            Step::Stream => self.stream(generation, false).await,
            Step::Wake => {
                if let Err(error) = self.client.clone().resume_computer(self.bot).await {
                    self.land(generation, |v| v.fail(error.to_string()));
                    return Step::Done;
                }
                self.stream(generation, true).await
            }
            Step::StartUpgrade => match self.client.clone().upgrade_computer(self.bot).await {
                Ok(()) => Step::WatchUpgrade,
                Err(error) => {
                    self.land(generation, |v| v.refuse_upgrade(error.to_string()));
                    Step::Check
                }
            },
            Step::WatchUpgrade => loop {
                timer(Duration::from_secs(3)).await;
                match self.client.clone().computer(self.bot).await {
                    Ok(state) if state.upgrade == Some(ComputerUpgrade::Running) => {}
                    Ok(_) => return Step::Check,
                    Err(
                        error @ (ClientError::Unauthorized
                        | ClientError::Api {
                            status: 400..=499, ..
                        }),
                    ) => {
                        self.land(generation, |v| v.fail(error.to_string()));
                        return Step::Done;
                    }
                    Err(_) => {}
                }
            },
            Step::Done => Step::Done,
        }
    }

    /// Streams the desktop until it ends; a wake next for a take-over that
    /// found the computer asleep.
    async fn stream(&self, generation: u64, wake: bool) -> Step {
        let mut stream = stream::open(self.client.clone(), self.bot, wake);
        self.change(|v| v.connected(stream.commands.clone(), wake));
        drop(stream.commands);
        while let Some(event) = stream.events.recv().await {
            if self.generation.get() != generation {
                return Step::Done;
            }
            if let Some(frame) = self.change(|v| v.event(event)) {
                self.show(frame);
            }
        }
        if self.generation.get() != generation {
            return Step::Done;
        }
        if self.change(Viewer::ended) && !wake {
            Step::Wake
        } else {
            Step::Done
        }
    }

    fn reset_memory(self: &Rc<Self>) {
        if !self.change(Viewer::begin_memory_reset) {
            return;
        }
        let this = self.clone();
        self.owner.run(|| {
            spawn(async move {
                let result = this.client.clone().reset_computer_memory(this.bot).await;
                this.change(|v| {
                    v.end_memory_reset(
                        result.map_err(|error| session::redact_keys(error.to_string())),
                    )
                });
                this.start(Step::Check);
            })
        });
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        if let Some(task) = self.session.get_mut().take() {
            task.cancel();
        }
        let bot = self.bot;
        if frames().with_untracked(|f| f.0.contains_key(&bot)) {
            frames().update(|f| {
                f.0.remove(&bot);
            });
        }
    }
}

thread_local! {
    static OPEN: Scopes<Uuid, Rc<Driver>> = Scopes::new("This computer is closed.");
}

fn driver(bot: &str) -> Result<Rc<Driver>, String> {
    let bot = parse_id(bot, "bot")?;
    let scope = OPEN.get(&bot)?;
    Ok(Rc::clone(&**scope))
}

/// Closes every computer, as a switch of servers does.
pub(crate) fn close_all() {
    OPEN.close_all();
}

/// The modifier keys of a key or pointer event, as TSX has them.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Keys {
    pub control: bool,
    pub shift: bool,
    pub alt: bool,
    pub platform: bool,
}

impl From<Keys> for Modifiers {
    fn from(keys: Keys) -> Self {
        Self {
            control: keys.control,
            shift: keys.shift,
            alt: keys.alt,
            platform: keys.platform,
        }
    }
}

/// A bot's request that the owner take over its computer, while it is
/// open.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Handoff {
    /// Its id, which settling it takes.
    pub id: String,
    /// The owner took over and has not handed it back.
    pub taken: bool,
    /// What the bot asked for.
    pub reason: String,
    /// When the owner took over (or the bot asked), `14:05` in local time.
    pub since: String,
}

/// A bot's computer: its live screen in the details panel's Computer tab
/// and expanded, and the owner's take-over.
#[module]
pub struct Computer;

#[module]
impl Computer {
    /// Opens `bot`'s computer while its tab shows, and starts reading it;
    /// the page's lease, which `close` ends.
    pub fn open(bot: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        let id = parse_id(&bot, "bot")?;
        let client = session::current()?.client.clone();
        let mut made = None;
        let lease = OPEN.open(id, || {
            let driver = Rc::new(Driver {
                bot: id,
                client,
                owner: Owner::current(),
                viewer: RefCell::new(Viewer::default()),
                view: signal(Viewer::default().state()),
                session: RefCell::new(None),
                generation: Cell::new(0),
            });
            made = Some(driver.clone());
            Ok(driver)
        })?;
        if let Some(driver) = made {
            driver.start(Step::Check);
        }
        Ok(lease)
    }

    /// Ends the page's `lease`; the last closes the computer and its stream.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        OPEN.release(lease);
    }

    /// The screen's state, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Signal<ComputerView>, String> {
        Ok(OPEN.leased(lease)?.scope().view)
    }

    /// A click on the screen: expands it from the panel, or wakes it,
    /// or reconnects after a failure.
    pub fn press(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let driver = driver(&bot)?;
        let expanded = driver.viewer.borrow().state().expanded;
        let wake = if expanded {
            !driver.viewer.borrow().live()
        } else {
            driver.change(Viewer::open)
        };
        if wake {
            driver.start(Step::Wake);
        }
        Ok(())
    }

    /// Expands the screen and takes control as soon as it is live, waking
    /// the computer first when it sleeps.
    pub fn take_over(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let driver = driver(&bot)?;
        if driver.change(Viewer::take_over) {
            driver.start(Step::Wake);
        }
        Ok(())
    }

    /// Back to the panel, watching.
    pub fn collapse(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        driver(&bot)?.change(Viewer::collapse);
        Ok(())
    }

    /// Watching (`"watch"`) or in control (`"control"`), from the expanded
    /// screen's switch.
    pub fn set_mode(bot: String, mode: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let mode = match mode.as_str() {
            "control" => DesktopMode::Control,
            _ => DesktopMode::Watch,
        };
        driver(&bot)?.change(|v| v.set_mode(mode));
        Ok(())
    }

    /// Lets go of every key and button, as losing the focus does.
    pub fn release(bot: String) -> Result<(), String> {
        driver(&bot)?.change(Viewer::release);
        Ok(())
    }

    /// Upgrades the computer to the latest image.
    pub fn upgrade(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        driver(&bot)?.start(Step::StartUpgrade);
        Ok(())
    }

    /// Lowers the computer's raised memory to the configured size, which
    /// restarts it.
    pub fn reset_memory(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        driver(&bot)?.reset_memory();
        Ok(())
    }

    /// The pointer moved to `at` over the screen view.
    pub fn pointer_move(bot: String, at: At) -> Result<(), String> {
        driver(&bot)?.viewer.borrow_mut().pointer_move(at);
        Ok(())
    }

    /// A mouse button (`"left"`, `"middle"`, `"right"`) went down or up at
    /// `at`.
    pub fn pointer_button(
        bot: String,
        button: String,
        down: bool,
        at: At,
        keys: Keys,
    ) -> Result<(), String> {
        driver(&bot)?.change(|v| v.pointer_button(&button, down, at, keys.into()));
        Ok(())
    }

    /// A middle click at `at`; `text` is the host clipboard's, which the
    /// guest gets first, as its apps may paste on it.
    pub fn middle_click(bot: String, at: At, keys: Keys, text: String) -> Result<(), String> {
        driver(&bot)?.change(|v| v.middle_click(at, keys.into(), &text));
        Ok(())
    }

    /// The wheel moved by `(dx, dy)` over `at`; `lines` for a mouse
    /// wheel's notches, points for a touchpad.
    pub fn wheel(bot: String, at: At, dx: f64, dy: f64, lines: bool) -> Result<(), String> {
        driver(&bot)?.change(|v| v.wheel(at, (dx, dy), lines));
        Ok(())
    }

    /// A key went down or up: `id` is its physical code (or its name), `key`
    /// what it types or its name, as `KeyEvent` spells them.
    pub fn key(bot: String, id: String, key: String, down: bool, keys: Keys) -> Result<(), String> {
        driver(&bot)?.change(|v| v.key(&id, &key, down, keys.into()));
        Ok(())
    }

    /// Types `text` in the guest: what an input method committed, or a key
    /// typed, on a system whose text comes apart from its keys (macOS).
    pub fn type_text(bot: String, text: String) -> Result<(), String> {
        driver(&bot)?.change(|v| v.type_text(&text));
        Ok(())
    }

    /// Whether `key` with `keys` pastes in the guest, so TSX reads the
    /// clipboard and calls `paste` instead of `key`.
    pub fn pastes(key: String, keys: Keys) -> bool {
        input::pastes(&key, keys.into())
    }

    /// Pastes the host clipboard's `text` in the guest; `mac` turns Cmd+V
    /// into the guest's Ctrl+V.
    pub fn paste(
        bot: String,
        id: String,
        key: String,
        keys: Keys,
        text: String,
        mac: bool,
    ) -> Result<(), String> {
        driver(&bot)?.change(|v| v.paste(&id, &key, keys.into(), &text, mac));
        Ok(())
    }

    /// Gives the guest the host clipboard's `text` when it changed, as the
    /// window coming to the front does.
    pub fn share_clipboard(bot: String, text: String) -> Result<(), String> {
        driver(&bot)?.change(|v| v.share_clipboard(&text));
        Ok(())
    }

    /// The open take-over request in the chat `lease` holds (`Chats.open`),
    /// live.
    pub fn handoff(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<Option<Handoff>>, String> {
        let (chat, owner) = crate::room::leased_chat(lease)?;
        Ok(owner.run(move || {
            computed(move || {
                chat.with(|chat| {
                    let handoff = chat.conversation()?.open_handoff()?;
                    Some(Handoff {
                        id: handoff.id.to_string(),
                        taken: handoff.status == HandoffStatus::Taken,
                        reason: handoff.reason.clone(),
                        since: handoff
                            .taken_at
                            .unwrap_or(handoff.created_at)
                            .with_timezone(&chrono::Local)
                            .format("%H:%M")
                            .to_string(),
                    })
                })
            })
        }))
    }

    /// Takes over (`"take"`), hands back (`"handBack"`) or declines
    /// (`"dismiss"`) `bot`'s take-over request `handoff`. Each is keyed by
    /// the request's id, so repeating it is safe.
    pub async fn settle(bot: String, handoff: String, action: String) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let handoff = parse_id(&handoff, "take-over request")?;
        let action = match action.as_str() {
            "take" => HandoffAction::Take,
            "handBack" => HandoffAction::HandBack,
            "dismiss" => HandoffAction::Dismiss,
            other => return Err(format!("Unknown take-over action `{other}`.")),
        };
        let client = session::current()?.client.clone();
        client
            .settle_handoff(bot, handoff, action)
            .await
            .map_err(|error| session::redact_keys(error.to_string()))
    }
}

/// The props of [`ComputerScreen`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct ComputerScreenProps {
    /// The bot whose screen it shows, open with `Computer.open`.
    pub bot: Prop<SharedString>,
}

/// A bot's live screen, letterboxed in the view; empty until a frame came.
#[component]
pub fn ComputerScreen(props: ComputerScreenProps) -> impl IntoElement {
    let src = move || {
        let bot = Uuid::parse_str(&props.bot.get()).ok();
        frames()
            .with(|f| bot.and_then(|bot| f.0.get(&bot).cloned()))
            .unwrap_or_else(|| ImageSrc::from(""))
    };
    image(src)
        .absolute()
        .inset_0()
        .object_fit(ResizeMode::Contain)
        .label("Computer screen")
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::computers::ComputerState;

    fn computer(state: &str) -> ComputerState {
        serde_json::from_value(serde_json::json!({
            "bot_id": null, "state": state, "desired_state": "auto",
            "desktop_available": true, "default_memory_mib": 4096,
            "runtime_name": null, "cpus": 2, "active_leases": 0,
            "last_used_at": null, "last_error": null,
            "image": "else-guest:2", "latest_image": "else-guest:3", "memory_mib": 4096
        }))
        .unwrap()
    }

    /// A driver with no session running, as `Computer.open` makes one.
    fn driver() -> Rc<Driver> {
        let profile =
            crate::server::Profile::parse("https://computer.example", &"k".repeat(43)).unwrap();
        Rc::new(Driver {
            bot: Uuid::from_u128(1),
            client: crate::api::connect(&profile).unwrap(),
            owner: Owner::detached(),
            viewer: RefCell::new(Viewer::default()),
            view: signal(Viewer::default().state()),
            session: RefCell::new(None),
            generation: Cell::new(1),
        })
    }

    fn screen(driver: &Driver) -> (String, String) {
        let view = driver.view.get_untracked();
        (view.screen, view.title)
    }

    fn asleep() -> (String, String) {
        ("asleep".into(), "Computer is asleep".into())
    }

    #[test]
    fn an_asleep_computer_is_polled_without_leaving_the_asleep_screen() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let driver = driver();
        driver.prepare(Step::Check);
        assert_eq!(
            screen(&driver),
            ("loading".into(), "Checking computer…".into())
        );
        let next = driver.land(1, |v| Step::after(v.checked(computer("stopped"))));
        assert_eq!(next, Some(Step::Poll));
        driver.prepare(Step::Poll);
        assert_eq!(screen(&driver), asleep());
        // Still asleep at the next poll: it polls again, the screen unchanged.
        let next = driver.land(1, |v| Step::after(v.checked(computer("stopped"))));
        assert_eq!(next, Some(Step::Poll));
        driver.prepare(Step::Poll);
        assert_eq!(screen(&driver), asleep());
        // Running at last: it streams.
        let next = driver.land(1, |v| Step::after(v.checked(computer("running"))));
        assert_eq!(next, Some(Step::Stream));
    }

    #[test]
    fn a_take_over_wakes_an_asleep_computer() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let driver = driver();
        driver.prepare(Step::Check);
        // Asked while the state is being read: no wake yet, but the check
        // that finds it asleep wakes it.
        assert!(!driver.change(Viewer::take_over));
        let next = driver.land(1, |v| Step::after(v.checked(computer("stopped"))));
        assert_eq!(next, Some(Step::Wake));
        driver.prepare(Step::Wake);
        assert_eq!(screen(&driver), ("waking".into(), "Waking up…".into()));
    }

    #[test]
    fn a_refused_upgrade_says_why_and_reads_the_computer_again() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let driver = driver();
        driver.prepare(Step::Check);
        driver.land(1, |v| v.checked(computer("running")));
        driver.prepare(Step::StartUpgrade);
        assert_eq!(
            screen(&driver),
            ("upgrading".into(), "Upgrading computer…".into())
        );
        driver.land(1, |v| v.refuse_upgrade("409: a task is running".into()));
        driver.prepare(Step::Check);
        let view = driver.view.get_untracked();
        assert_eq!(view.screen, "loading");
        assert_eq!(
            view.upgrade.map(|note| (note.message, note.action)),
            Some((
                "409: a task is running".into(),
                Some("Try upgrading again".into())
            ))
        );
    }

    #[test]
    fn a_stale_sessions_answer_lands_nowhere() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let driver = driver();
        driver.prepare(Step::Check);
        driver.land(1, |v| v.checked(computer("stopped")));
        driver.prepare(Step::Poll);
        // A wake started session 2; session 1's late answers are dropped.
        driver.generation.set(2);
        driver.prepare(Step::Wake);
        assert_eq!(
            driver.land(1, |v| Step::after(v.checked(computer("stopped")))),
            None
        );
        assert_eq!(driver.land(1, |v| v.fail("timed out".into())), None);
        assert_eq!(screen(&driver), ("waking".into(), "Waking up…".into()));
        assert_eq!(driver.land(2, |v| v.fail("timed out".into())), Some(()));
        assert_eq!(driver.view.get_untracked().screen, "failed");
    }
}

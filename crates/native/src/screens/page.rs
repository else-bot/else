//! What TSX imports for a bot's details and the screens opened from it:
//! `Details` (the details, rules, routines and triggers) and `BotModel`
//! (the model picker). Each keeps its state in Rust under its own owner,
//! opened while a page of the bot shows and counted like a chat's room;
//! TSX reads display-ready state and calls the actions.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use chrono::{Local, Utc};
use else_client::request::Request;
use else_wire::conversation::BotExtras;
use else_wire::routines::Routine;
use else_wire::rules::{DiffOp, RulesFile};
use else_wire::settings::{FAST_TIER, ProfileChoice};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::automation::{self, Gone};
use super::details::{self, Lines};
use super::model::{self, ProfileInfo, Reconciled};
use super::routine::{self, Change};
use super::rules;
use super::{problem, submit_and_wait};
use crate::session::{self, Chat};
use crate::tsx::wire_name;

fn uuid(id: &str, what: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a {what} id."))
}

// ---- What TSX reads ---------------------------------------------------------

/// One item of a details list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DetailsItem {
    /// Unique in the screen.
    pub key: String,
    /// `"routine"` (a routine or reminder, opening its page), `"watcher"`,
    /// `"mail"`, `"social"` or `"webhook"` (opening an action sheet).
    pub kind: String,
    /// What the actions take: the routine's, watcher's, trigger's or
    /// webhook's id; a mail trigger's account.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Detail lines under it.
    pub lines: Vec<String>,
    /// A line in orange: it needs the owner.
    pub warning: Option<String>,
    /// Its task or instructions, cut to three lines.
    pub body: Option<String>,
    /// A trigger wakes the bot now: its sheet offers Turn Off, else Turn On.
    pub on: bool,
    /// Its action sheet's title.
    pub sheet_title: String,
    /// Its sheet's delete action ("Delete Trigger", "Delete Webhook"); none
    /// for a watcher, which is stopped.
    pub delete_label: Option<String>,
    /// What the delete's confirmation says under "Delete <sheet title>?".
    pub delete_note: Option<String>,
}

/// One list of the details: its title, then its items or what to ask the
/// bot while it is empty.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DetailsList {
    /// "Routines", "Reminders", "Watching" or "Triggers".
    pub title: String,
    /// What shows with no items.
    pub empty: String,
    pub items: Vec<DetailsItem>,
}

/// A bot's details, as the screen shows them.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DetailsState {
    /// The bot is on the list.
    pub found: bool,
    pub name: String,
    pub avatar_shape: String,
    pub avatar_color: String,
    /// The Model row's value.
    pub model: String,
    /// The Rules row's value.
    pub rules: String,
    /// The Rules row opens the rules.
    pub rules_open: bool,
    /// The Category row's value.
    pub category: String,
    /// The server saved it muted.
    pub muted: bool,
    /// A mute change is under way.
    pub mute_busy: bool,
    /// Under the mute switch: why the last change failed, or what muting
    /// does.
    pub mute_note: String,
    /// The server's main bot, which cannot be deleted.
    pub main: bool,
    /// The delete is under way.
    pub delete_busy: bool,
    /// Why the delete failed.
    pub delete_problem: Option<String>,
    /// The lists: `"loading"`, `"failed"` or `"ready"`.
    pub lists: String,
    /// Why they failed to load.
    pub lists_problem: Option<String>,
    /// A newer page is being fetched after a gap.
    pub stale: bool,
    /// Routines, Reminders, Watching and Triggers.
    pub sections: Vec<DetailsList>,
}

/// One rule.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RuleItem {
    pub title: String,
    pub body: String,
}

/// One saved version of the rules, in the history.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VersionItem {
    /// What `version` takes.
    pub version: f64,
    /// What changed ("Added Weekly report").
    pub title: String,
    /// "v4 · You · today 09:12".
    pub byline: String,
}

/// The Rules screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RulesState {
    /// The rules have loaded: until then the screen shows nothing.
    pub loaded: bool,
    pub rules: Vec<RuleItem>,
    pub history: Vec<VersionItem>,
}

/// A line of a version's diff.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DiffItem {
    /// The line, marked `+ `, `− ` or two spaces.
    pub text: String,
    /// `"add"`, `"remove"` or `"same"`.
    pub tone: String,
}

/// One version's screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VersionState {
    /// The version is in the history.
    pub found: bool,
    pub title: String,
    pub byline: String,
    /// What the owner said, quoted.
    pub words: Option<String>,
    pub diff: Vec<DiffItem>,
    /// Undo or Restore's button ("Undo This Change", "Restore v2").
    pub action: Option<String>,
    /// It clears every rule: in red.
    pub destructive: bool,
    /// What `restore` takes.
    pub target: f64,
    pub expected: f64,
    /// What the confirmation says.
    pub confirm_note: String,
    /// The restore is under way.
    pub busy: bool,
    pub problem: Option<String>,
}

/// One routine's or reminder's screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct RoutineState {
    /// It is on the loaded lists.
    pub found: bool,
    /// It left the loaded lists: its page closes.
    pub gone: bool,
    /// What shows when it is not found.
    pub missing: String,
    /// The page's title: its name.
    pub title: String,
    pub reminder: bool,
    /// "When" or "Schedule".
    pub when_title: String,
    pub when: Vec<String>,
    /// Its last run, under its schedule.
    pub last: Option<String>,
    pub task: String,
    pub enabled: bool,
    pub quiet: bool,
    /// Under the switches.
    pub note: String,
    /// Retry Now shows.
    pub can_retry: bool,
    /// "Retry Now" or "Retrying…".
    pub retry_label: String,
    /// A retry runs on the server already.
    pub retrying: bool,
    /// Clear Failures shows.
    pub failed: bool,
    /// The failures shown, which Clear Failures clears and no newer ones.
    pub failure_revision: f64,
    /// "Delete Routine" or "Delete Reminder".
    pub delete_label: String,
    /// What the delete's confirmation says.
    pub delete_note: String,
    /// A change is under way.
    pub busy: bool,
    pub problem: Option<String>,
}

// ---- The details page -------------------------------------------------------

/// Requests by what they act on.
type Requests<K, Op> = RefCell<HashMap<K, Signal<Request<Op>>>>;

/// A bot's details while a page of it shows.
struct Page {
    open: Cell<u32>,
    owner: Owner,
    /// The room's owner, live until every room closes (a server switch).
    room: Owner,
    chat: Signal<Chat>,
    /// The details page is the top of the stack: coming back reads the
    /// model and rules again.
    on_top: Signal<bool>,
    model: Resource<ProfileInfo, String>,
    rules: Resource<RulesFile, String>,
    mute: Signal<Request<bool>>,
    delete: Signal<Request<()>>,
    restores: Requests<i64, (i64, i64)>,
    changes: Requests<Uuid, Change>,
    /// The memos handed to TSX, by what they show, so a page shown again
    /// reads the same one.
    memos: RefCell<HashMap<String, Box<dyn Any>>>,
}

thread_local! {
    static PAGES: RefCell<HashMap<Uuid, Rc<Page>>> = RefCell::default();
}

fn page(bot: Uuid) -> Result<Rc<Page>, String> {
    PAGES
        .with(|pages| pages.borrow().get(&bot).cloned())
        .ok_or_else(|| "These details are closed.".to_owned())
}

impl Page {
    /// `f` of the open chat; none once its room has closed.
    fn chat<R>(&self, f: impl FnOnce(&Chat) -> R) -> Option<R> {
        self.room.is_live().then(|| self.chat.with(f))
    }

    /// The memo for `key`, made once under the page.
    fn memo<T: Clone + PartialEq + 'static>(
        &self,
        key: String,
        make: impl FnOnce() -> Memo<T>,
    ) -> Memo<T> {
        if let Some(memo) = self
            .memos
            .borrow()
            .get(&key)
            .and_then(|m| m.downcast_ref::<Memo<T>>())
        {
            return *memo;
        }
        let memo = self.owner.run(make);
        self.memos.borrow_mut().insert(key, Box::new(memo));
        memo
    }

    fn request<K: std::hash::Hash + Eq, Op: Clone + PartialEq + 'static>(
        &self,
        map: &Requests<K, Op>,
        key: K,
    ) -> Signal<Request<Op>> {
        *map.borrow_mut()
            .entry(key)
            .or_insert_with(|| self.owner.run(|| signal(Request::Idle)))
    }
}

fn open_page(bot: Uuid) -> Result<(), String> {
    crate::room::open(bot)?;
    if let Ok(page) = page(bot) {
        page.open.set(page.open.get() + 1);
        return Ok(());
    }
    let (room, chat) = match crate::room::chat(bot) {
        Ok(found) => found,
        Err(err) => {
            crate::room::close(bot);
            return Err(err);
        }
    };
    let (owner, page) = Owner::detached().run(|| {
        nsh_core::element::create_root(move || {
            let on_top = signal(true);
            let live = move || room.is_live();
            // Reconnecting reads again. The first read does not wait for
            // the socket: a proxy may serve HTTP while it blocks WebSockets.
            let reachable = computed(move || {
                !matches!(
                    session::live_state().get(),
                    session::LiveState::Offline(_) | session::LiveState::Unauthorized
                )
            });
            // The model is read again after each bot.updated: the bot may
            // have changed its own model.
            let updates = computed(move || {
                if live() {
                    chat.with(|c| c.conversation().map_or(0, |c| c.bot_updates()))
                } else {
                    0
                }
            });
            let model = resource(
                move || on_top.get().then(|| (updates.get(), reachable.get())),
                move |_, _| async move {
                    let server = session::server_checked()?;
                    model::load_profile(server.client.clone(), bot)
                        .await
                        .map_err(|err| server.redact(err))
                },
            );
            // The rules are read again whenever the bot saves a new
            // version, also while the Rules page shows them.
            let version = computed(move || {
                live()
                    .then(|| chat.with(|c| c.conversation().and_then(|c| c.extras().rules_version)))
                    .flatten()
            });
            let rules = resource(
                move || Some((version.get(), on_top.get(), reachable.get())),
                move |_, _| async move {
                    let server = session::server_checked()?;
                    server
                        .client
                        .clone()
                        .rules(bot)
                        .await
                        .map_err(|err| server.redact(err.to_string()))
                },
            );
            Page {
                open: Cell::new(1),
                owner: Owner::current(),
                room,
                chat,
                on_top,
                model,
                rules,
                mute: signal(Request::Idle),
                delete: signal(Request::Idle),
                restores: RefCell::default(),
                changes: RefCell::default(),
                memos: RefCell::default(),
            }
        })
    });
    debug_assert_eq!(owner, page.owner);
    PAGES.with(|pages| pages.borrow_mut().insert(bot, Rc::new(page)));
    Ok(())
}

fn close_page(bot: Uuid) {
    if let Ok(page) = page(bot) {
        let left = page.open.get().saturating_sub(1);
        page.open.set(left);
        if left == 0 {
            PAGES.with(|pages| pages.borrow_mut().remove(&bot));
            page.owner.dispose();
        }
    }
    crate::room::close(bot);
}

fn item(key: String, kind: &str, id: Uuid, title: String, lines: Lines) -> DetailsItem {
    DetailsItem {
        key,
        kind: kind.to_owned(),
        id: id.to_string(),
        sheet_title: title.clone(),
        title,
        lines: lines.lines,
        warning: lines.warning,
        body: lines.body,
        ..DetailsItem::default()
    }
}

fn routine_item(routine: &Routine) -> DetailsItem {
    item(
        format!("routine-{}", routine.id),
        "routine",
        routine.id,
        routine.name.clone(),
        details::routine_lines(routine),
    )
}

fn sections(extras: &BotExtras) -> Vec<DetailsList> {
    let now = Utc::now();
    let today = Local::now().date_naive();
    let watching = details::watchers(extras)
        .map(|w| {
            item(
                format!("watcher-{}", w.id),
                "watcher",
                w.id,
                w.purpose.clone(),
                Lines {
                    lines: details::watcher_lines(w, now, today),
                    ..Lines::default()
                },
            )
        })
        .collect();
    let trigger = |mut item: DetailsItem, on: bool, sheet: String, delete: &str, note: &str| {
        item.on = on;
        item.sheet_title = sheet;
        item.delete_label = Some(delete.to_owned());
        item.delete_note = Some(note.to_owned());
        item
    };
    let mail = extras.mail_triggers.iter().map(|t| {
        trigger(
            item(
                format!("mail-{}", t.account_id),
                "mail",
                t.account_id,
                t.address.clone(),
                details::mail_lines(t),
            ),
            t.wake,
            format!("New mail at {}", t.address),
            "Delete Trigger",
            automation::DELETE_TRIGGER,
        )
    });
    let social = extras.social_triggers.iter().map(|t| {
        trigger(
            item(
                format!("social-{}", t.id),
                "social",
                t.id,
                t.title().to_owned(),
                details::social_lines(t),
            ),
            t.enabled,
            t.title().to_owned(),
            "Delete Trigger",
            automation::DELETE_TRIGGER,
        )
    });
    let webhooks = extras.webhooks.iter().map(|w| {
        trigger(
            item(
                format!("webhook-{}", w.id),
                "webhook",
                w.id,
                w.name.clone(),
                details::webhook_lines(w),
            ),
            w.enabled,
            w.name.clone(),
            "Delete Webhook",
            automation::DELETE_WEBHOOK,
        )
    });
    vec![
        DetailsList {
            title: "Routines".into(),
            empty: details::ROUTINES_EMPTY.into(),
            items: details::routines(extras)
                .into_iter()
                .map(routine_item)
                .collect(),
        },
        DetailsList {
            title: "Reminders".into(),
            empty: details::REMINDERS_EMPTY.into(),
            items: details::reminders(extras)
                .into_iter()
                .map(routine_item)
                .collect(),
        },
        DetailsList {
            title: "Watching".into(),
            empty: details::WATCHING_EMPTY.into(),
            items: watching,
        },
        DetailsList {
            title: "Triggers".into(),
            empty: details::TRIGGERS_EMPTY.into(),
            items: mail.chain(social).chain(webhooks).collect(),
        },
    ]
}

fn details_state(bot: Uuid, page: &Page) -> DetailsState {
    let mut state = session::bots().with(|bots| {
        let record = bots.list.iter().find(|b| b.id == bot);
        DetailsState {
            found: record.is_some(),
            name: record.map(|b| b.name.clone()).unwrap_or_default(),
            avatar_shape: record
                .map(|b| wire_name(&b.avatar.shape))
                .unwrap_or_default(),
            avatar_color: record
                .map(|b| wire_name(&b.avatar.color))
                .unwrap_or_default(),
            category: details::category_name(bots, bot),
            muted: record.is_some_and(|b| b.muted),
            main: bots.default_bot_id == Some(bot),
            ..DetailsState::default()
        }
    });
    state.model = page
        .model
        .with(|info| details::model_detail(info, page.model.with_error(|e| e.is_some())));
    (state.rules, state.rules_open) = page
        .rules
        .with(|file| details::rules_detail(file, page.rules.with_error(|e| e.is_some())));
    page.mute.with(|r| {
        state.mute_busy = r.busy();
        state.mute_note = problem(r).unwrap_or_else(|| details::MUTE_NOTE.to_owned());
    });
    page.delete.with(|r| {
        state.delete_busy = r.busy();
        state.delete_problem = problem(r);
    });
    let lists = page.chat(|chat| match chat {
        Chat::Loading => ("loading", None, false, Vec::new()),
        Chat::Failed(message) => ("failed", Some(message.clone()), false, Vec::new()),
        Chat::Ready(c) => ("ready", None, false, sections(c.extras())),
        Chat::Recovering(c) => ("ready", None, true, sections(c.extras())),
    });
    let (lists, lists_problem, stale, sections) = lists.unwrap_or((
        "failed",
        Some("This chat is closed.".into()),
        false,
        Vec::new(),
    ));
    state.lists = lists.to_owned();
    state.lists_problem = lists_problem;
    state.stale = stale;
    state.sections = sections;
    state
}

fn rules_state(bot: Uuid, file: Option<&RulesFile>) -> RulesState {
    let Some(file) = file else {
        return RulesState::default();
    };
    RulesState {
        loaded: true,
        rules: file
            .sections
            .iter()
            .map(|s| RuleItem {
                title: s.title.clone(),
                body: s.body.clone(),
            })
            .collect(),
        history: file
            .history
            .iter()
            .map(|v| VersionItem {
                version: v.version as f64,
                title: v.title(),
                byline: rules::byline(bot, v),
            })
            .collect(),
    }
}

fn version_state(bot: Uuid, number: i64, file: Option<&RulesFile>) -> VersionState {
    let Some((file, version)) =
        file.and_then(|f| Some((f, f.history.iter().find(|v| v.version == number)?)))
    else {
        return VersionState::default();
    };
    let action = rules::target(file, number);
    let words = version.owner_words.trim();
    VersionState {
        found: true,
        title: version.title(),
        byline: rules::byline(bot, version),
        words: (!words.is_empty()).then(|| format!("“{words}”")),
        diff: version
            .diff
            .iter()
            .map(|line| {
                let (mark, tone) = match line.op {
                    DiffOp::Add => ("+ ", "add"),
                    DiffOp::Remove => ("− ", "remove"),
                    _ => ("  ", "same"),
                };
                DiffItem {
                    text: format!("{mark}{}", line.text),
                    tone: tone.to_owned(),
                }
            })
            .collect(),
        destructive: action.as_ref().is_some_and(|(target, _)| *target == 0),
        target: action.as_ref().map_or(0.0, |(target, _)| *target as f64),
        action: action.map(|(_, label)| label),
        expected: file.version as f64,
        confirm_note: rules::RESTORE_NOTE.to_owned(),
        busy: false,
        problem: None,
    }
}

fn routine_state(current: Option<&Routine>, loaded: bool) -> RoutineState {
    let Some(r) = current else {
        return RoutineState {
            gone: loaded,
            missing: routine::GONE.to_owned(),
            title: "Routine".to_owned(),
            ..RoutineState::default()
        };
    };
    let reminder = r.run_at.is_some();
    let mut when = vec![r.schedule()];
    when.extend(r.next_run());
    RoutineState {
        found: true,
        gone: false,
        missing: String::new(),
        title: r.name.clone(),
        reminder,
        when_title: if reminder { "When" } else { "Schedule" }.to_owned(),
        when,
        last: r.last_run_line().map(|(line, _)| line),
        task: r.prompt.clone(),
        enabled: r.enabled,
        quiet: r.quiet,
        note: routine::note(r),
        can_retry: routine::retryable(r),
        retry_label: if r.retrying {
            "Retrying…"
        } else {
            "Retry Now"
        }
        .to_owned(),
        retrying: r.retrying,
        failed: r.failed_runs > 0,
        failure_revision: r.failure_revision as f64,
        delete_label: if reminder {
            "Delete Reminder"
        } else {
            "Delete Routine"
        }
        .to_owned(),
        delete_note: routine::delete_note(reminder).to_owned(),
        busy: false,
        problem: None,
    }
}

fn find_routine(page: &Page, id: Uuid) -> Option<Routine> {
    page.chat(|c| {
        c.conversation().and_then(|conversation| {
            conversation
                .extras()
                .routines
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|r| r.id == id)
                .cloned()
        })
    })
    .flatten()
}

fn send_change(
    bot: Uuid,
    id: Uuid,
    page: &Page,
    change: Change,
) -> impl Future<Output = bool> + use<> {
    let request = page.request(&page.changes, id);
    let server = session::server_checked();
    async move {
        let Ok(server) = server else { return false };
        let client = server.client.clone();
        let retry = match &change {
            Change::Retry(_) => Some(id),
            _ => None,
        };
        submit_and_wait(
            request,
            change,
            move |change| change.send(client, bot, id),
            move |()| {
                if let Some(id) = retry {
                    routine::retried(id);
                }
                // The bot's update brings the routine as the server saved it.
                request.try_set(Request::Idle);
            },
        )
        .await
        .is_some()
    }
}

/// A bot's details and the screens opened from them: its rows, mute and
/// delete, its rules and their history, its routines, and what watches or
/// wakes it. Open it while a page of the bot shows and close it when the
/// page goes; the pages of one bot share it, and it keeps the bot's chat
/// open for its lists.
#[module]
pub struct Details;

#[module]
impl Details {
    /// Opens `bot`'s details (and its chat), or counts one more page.
    pub fn open(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        open_page(uuid(&bot, "bot")?)
    }

    /// Counts one page of `bot`'s details fewer; the last closes them.
    pub fn close(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        close_page(uuid(&bot, "bot")?);
        Ok(())
    }

    /// The details page is on top of the stack, or not: coming back to it
    /// reads the model and rules again, as another device may have changed
    /// them.
    pub fn shown(bot: String, top: bool, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        page(uuid(&bot, "bot")?)?.on_top.set(top);
        Ok(())
    }

    /// The details, live.
    pub fn state(bot: String, cx: &mut ModuleCx) -> Result<Memo<DetailsState>, String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let page = page(bot)?;
        // Weak: the memo is kept in the page it reads.
        let held = Rc::downgrade(&page);
        Ok(page.memo("details".into(), move || {
            computed(move || {
                held.upgrade()
                    .map(|page| details_state(bot, &page))
                    .unwrap_or_default()
            })
        }))
    }

    /// Mutes or unmutes the bot; the switch shows what the server saved.
    pub fn set_muted(bot: String, muted: bool, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let request = page(bot)?.mute;
        let client = session::server_checked()?.client.clone();
        session::submit(
            request,
            muted,
            move |on| client.set_muted(bot, on),
            move |saved| {
                session::update_bot(saved);
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Deletes the bot, once the owner confirmed: its work stops and it
    /// leaves the list; its history, memory and files are kept. Whether it
    /// was deleted: then close its screens. Else the state says why.
    pub async fn delete_bot(bot: String) -> Result<bool, String> {
        let bot = uuid(&bot, "bot")?;
        let request = page(bot)?.delete;
        let client = session::server_checked()?.client.clone();
        Ok(submit_and_wait(
            request,
            (),
            move |()| client.delete_bot(bot),
            |_| {
                session::refresh_bots();
            },
        )
        .await
        .is_some())
    }

    /// The Rules screen, from the details' read: a rule the bot changes
    /// updates it too.
    pub fn rules(bot: String, cx: &mut ModuleCx) -> Result<Memo<RulesState>, String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let page = page(bot)?;
        let rules = page.rules;
        Ok(page.memo("rules".into(), move || {
            computed(move || rules.with(|file| rules_state(bot, file)))
        }))
    }

    /// Version `version` of the rules, with Undo or Restore.
    pub fn version(
        bot: String,
        version: f64,
        cx: &mut ModuleCx,
    ) -> Result<Memo<VersionState>, String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let number = version as i64;
        let page = page(bot)?;
        let rules = page.rules;
        let request = page.request(&page.restores, number);
        Ok(page.memo(format!("version-{number}"), move || {
            computed(move || {
                let mut state = rules.with(|file| version_state(bot, number, file));
                request.with(|r| {
                    state.busy = r.busy();
                    state.problem = problem(r);
                });
                state
            })
        }))
    }

    /// Restores version `target` of the rules, once the owner confirmed;
    /// refused when the rules are no longer at `expected`. The history then
    /// shows what the server kept.
    pub fn restore(
        bot: String,
        version: f64,
        target: f64,
        expected: f64,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let page = page(bot)?;
        let request = page.request(&page.restores, version as i64);
        let rules = page.rules;
        // The resource goes with the page; a restore can outlive it.
        let owner = page.owner;
        let refetch = move || {
            if owner.is_live() {
                rules.refetch();
            }
        };
        let client = session::server_checked()?.client.clone();
        session::submit(
            request,
            (target as i64, expected as i64),
            move |(target, expected)| async move {
                let result = client.restore_rules(bot, target, expected).await;
                // Whatever the answer, the history shows what the server
                // kept: a refused or lost restore may have saved already.
                refetch();
                result
            },
            move |()| {
                request.try_set(Request::Idle);
                refetch();
            },
        );
        Ok(())
    }

    /// Routine or reminder `routine`, from the open chat: it follows live
    /// updates.
    pub fn routine(
        bot: String,
        routine: String,
        cx: &mut ModuleCx,
    ) -> Result<Memo<RoutineState>, String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&routine, "routine")?;
        let page = page(bot)?;
        let request = page.request(&page.changes, id);
        let held = Rc::downgrade(&page);
        Ok(page.memo(format!("routine-{id}"), move || {
            computed(move || {
                let Some(held) = held.upgrade() else {
                    return RoutineState::default();
                };
                let loaded = held.chat(|c| matches!(c, Chat::Ready(_))).unwrap_or(false);
                let current = find_routine(&held, id);
                let mut state = routine_state(current.as_ref(), loaded);
                request.with(|r| {
                    state.busy = r.busy();
                    state.problem = problem(r);
                });
                state
            })
        }))
    }

    /// Turns the routine on or off (`"enable"`), or its quiet runs
    /// (`"quiet"`).
    pub fn set_routine(
        bot: String,
        routine: String,
        setting: String,
        on: bool,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&routine, "routine")?;
        let change = match setting.as_str() {
            "enable" => Change::Enable(on),
            "quiet" => Change::Quiet(on),
            other => return Err(format!("{other} is not a routine setting.")),
        };
        let page = page(bot)?;
        let send = send_change(bot, id, &page, change);
        session::spawn_held(send);
        Ok(())
    }

    /// Runs the routine again now, under the same request ID until the
    /// server answered, so a resend never queues a second run.
    pub fn retry_routine(bot: String, routine: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&routine, "routine")?;
        let page = page(bot)?;
        let send = send_change(bot, id, &page, Change::Retry(routine::retry_id(id)));
        session::spawn_held(send);
        Ok(())
    }

    /// Clears the failures the page showed (`revision`, its
    /// `failureRevision`): a newer failure that came meanwhile stays, as the
    /// server refuses a stale clear.
    pub fn clear_failures(
        bot: String,
        routine: String,
        revision: f64,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&routine, "routine")?;
        let page = page(bot)?;
        find_routine(&page, id).ok_or_else(|| routine::GONE.to_owned())?;
        let seen = revision as i64;
        let send = send_change(bot, id, &page, Change::ClearFailures(seen));
        session::spawn_held(send);
        Ok(())
    }

    /// Deletes the routine, once the owner confirmed; whether it was
    /// deleted: then close its page.
    pub async fn delete_routine(bot: String, routine: String) -> Result<bool, String> {
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&routine, "routine")?;
        let page = page(bot)?;
        Ok(send_change(bot, id, &page, Change::Delete).await)
    }

    /// Stops a watcher; rejects with why it failed.
    pub async fn stop_watcher(bot: String, watcher: String) -> Result<(), String> {
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&watcher, "watcher")?;
        let client = session::server_checked()?.client.clone();
        automation::run(bot, Gone::Done, client.stop_watcher(bot, id)).await
    }

    /// Turns a trigger (`kind` `"mail"`, `"social"` or `"webhook"`, the
    /// item's `id`) on or off; rejects with why it failed. Turning mail
    /// back on never grants read the owner withdrew, nor brings back a
    /// trigger deleted meanwhile.
    pub async fn set_trigger(
        bot: String,
        kind: String,
        id: String,
        on: bool,
    ) -> Result<(), String> {
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&id, "trigger")?;
        let client = session::server_checked()?.client.clone();
        match kind.as_str() {
            "mail" if on => {
                automation::run(bot, Gone::Failure, client.resume_email_trigger(id, bot)).await
            }
            "mail" => {
                automation::run(bot, Gone::Failure, client.set_email_wake(id, bot, false)).await
            }
            "social" => {
                automation::run(bot, Gone::Failure, async {
                    client
                        .set_social_trigger_enabled(bot, id, on)
                        .await
                        .map(drop)
                })
                .await
            }
            "webhook" => {
                automation::run(bot, Gone::Failure, client.set_webhook_enabled(bot, id, on)).await
            }
            other => Err(format!("{other} is not a trigger.")),
        }
    }

    /// Deletes a trigger or webhook, once the owner confirmed; rejects with
    /// why it failed.
    pub async fn delete_trigger(bot: String, kind: String, id: String) -> Result<(), String> {
        let bot = uuid(&bot, "bot")?;
        let id = uuid(&id, "trigger")?;
        let client = session::server_checked()?.client.clone();
        match kind.as_str() {
            "mail" => automation::run(bot, Gone::Done, client.delete_email_trigger(id, bot)).await,
            "social" => {
                automation::run(bot, Gone::Done, client.delete_social_trigger(bot, id)).await
            }
            "webhook" => automation::run(bot, Gone::Done, client.delete_webhook(bot, id)).await,
            other => Err(format!("{other} is not a trigger.")),
        }
    }
}

// ---- The model picker -------------------------------------------------------

/// An option of a pick-one list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct OptionItem {
    /// What `pick` takes.
    pub id: String,
    pub label: String,
    /// Under the label: why a provider cannot be picked.
    pub detail: Option<String>,
    pub picked: bool,
    /// It can be picked; else it is dimmed.
    pub enabled: bool,
}

/// The Model screen.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ModelState {
    /// `"loading"`, `"failed"` or `"ready"`.
    pub status: String,
    /// Why it failed to load.
    pub problem: Option<String>,
    /// No provider lists models.
    pub empty: Option<String>,
    /// Over the lists: the bot's provider is gone.
    pub gone_note: Option<String>,
    /// Under the lists: the bot follows the defaults.
    pub follows_note: Option<String>,
    pub providers: Vec<OptionItem>,
    /// The picked provider's models, its model's reasoning efforts and
    /// speeds; empty when none applies.
    pub models: Vec<OptionItem>,
    pub efforts: Vec<OptionItem>,
    pub speeds: Vec<OptionItem>,
    /// "Save" or "Saving…".
    pub save_label: String,
    /// Save is enabled: the choice changed and no save is under way.
    pub can_save: bool,
    /// Why the last save failed.
    pub save_problem: Option<String>,
}

struct Picker {
    open: Cell<u32>,
    owner: Owner,
    load: Resource<ProfileInfo, String>,
    choice: Signal<Option<ProfileChoice>>,
    save: Signal<Request<ProfileChoice>>,
    ready: Memo<bool>,
    state: Memo<ModelState>,
}

thread_local! {
    static PICKERS: RefCell<HashMap<Uuid, Rc<Picker>>> = RefCell::default();
}

fn picker(bot: Uuid) -> Result<Rc<Picker>, String> {
    PICKERS
        .with(|p| p.borrow().get(&bot).cloned())
        .ok_or_else(|| "The model picker is closed.".to_owned())
}

fn model_state(
    info: Option<&ProfileInfo>,
    error: Option<String>,
    choice: Option<&ProfileChoice>,
) -> ModelState {
    let mut state = ModelState::default();
    let Some(info) = info else {
        state.status = if error.is_some() { "failed" } else { "loading" }.to_owned();
        state.problem = error;
        return state;
    };
    state.status = "ready".to_owned();
    if info.providers.is_empty() {
        state.empty = Some("No provider on the server lists models yet.".to_owned());
        return state;
    }
    state.gone_note = model::gone_note(info);
    state.follows_note = info
        .saved
        .as_ref()
        .is_none_or(|s| !s.own)
        .then(|| model::FOLLOWS_NOTE.to_owned());
    state.providers = info
        .providers
        .iter()
        .map(|p| {
            let detail = model::unusable(p);
            OptionItem {
                id: p.state.id.clone(),
                label: p.state.label.clone(),
                enabled: detail.is_none(),
                detail,
                picked: choice.is_some_and(|c| c.provider_id == p.state.id),
            }
        })
        .collect();
    let Some(choice) = choice else { return state };
    let Some(provider) = info
        .providers
        .iter()
        .find(|p| p.state.id == choice.provider_id)
    else {
        return state;
    };
    let Some(model) = provider.catalog.model(&choice.model) else {
        return state;
    };
    // A saved provider the server cannot run stays shown, but its options
    // cannot change until the owner picks a runnable one.
    let usable = provider.state.cli_available;
    let option = |id: &str, label: String, picked: bool| OptionItem {
        id: id.to_owned(),
        label,
        detail: None,
        picked,
        enabled: usable,
    };
    state.models = provider
        .catalog
        .models
        .iter()
        .map(|m| option(&m.id, m.label.clone(), m.id == choice.model))
        .collect();
    state.efforts = model
        .efforts
        .iter()
        .map(|e| {
            option(
                e,
                else_wire::settings::effort_label(e).to_owned(),
                *e == choice.reasoning_effort,
            )
        })
        .collect();
    if model.tiers.iter().any(|tier| tier == FAST_TIER) {
        state.speeds = vec![
            option(
                "default",
                "Standard".into(),
                choice.service_tier == "default",
            ),
            option(FAST_TIER, "Fast".into(), choice.service_tier == FAST_TIER),
        ];
    }
    state
}

fn open_picker(bot: Uuid) -> Result<(), String> {
    if let Ok(picker) = picker(bot) {
        picker.open.set(picker.open.get() + 1);
        return Ok(());
    }
    session::server_checked()?;
    let (owner, picker) = Owner::detached().run(|| {
        nsh_core::element::create_root(move || {
            let load = resource(
                || Some(()),
                move |(), _| async move {
                    let server = session::server_checked()?;
                    model::load_profile(server.client.clone(), bot)
                        .await
                        .map_err(|err| server.redact(err))
                },
            );
            let choice = signal(None::<ProfileChoice>);
            let save = signal(Request::<ProfileChoice>::Idle);
            // The picker opens on what the bot uses now, once it has loaded.
            let opened = stored(false);
            effect(move || {
                if let Some(info) = load.get()
                    && !opened.replace(true)
                {
                    choice.set(model::shown(&info.providers, info.saved.as_ref()));
                }
            });
            // Changed from what the bot uses now, own or followed: opening
            // the screen and tapping Save cannot pin the defaults by accident.
            let dirty = computed(move || match load.get() {
                Some(ProfileInfo { saved, .. }) => {
                    let chosen = choice.get();
                    chosen.is_some() && chosen != saved.map(|s| s.choice)
                }
                None => false,
            });
            let ready = computed(move || dirty.get() && !save.with(Request::busy));
            let state = computed(move || {
                let mut state = choice.with(|choice| {
                    load.with(|info| model_state(info, load.error(), choice.as_ref()))
                });
                save.with(|r| {
                    state.save_label = if r.busy() { "Saving…" } else { "Save" }.to_owned();
                    state.save_problem = match r {
                        Request::Failed(message) => Some(super::redact(message.clone())),
                        Request::Unconfirmed { error, .. } => {
                            model::save_problem(None, Some(&super::redact(error.clone())))
                        }
                        _ => None,
                    };
                });
                state.can_save = ready.get();
                state
            });
            Picker {
                open: Cell::new(1),
                owner: Owner::current(),
                load,
                choice,
                save,
                ready,
                state,
            }
        })
    });
    debug_assert_eq!(owner, picker.owner);
    PICKERS.with(|p| p.borrow_mut().insert(bot, Rc::new(picker)));
    Ok(())
}

/// A bot's provider and model, picked as iOS Settings picks one option:
/// the provider, its model, the reasoning effort and the speed. Open it
/// while its page shows; Save saves it to the bot.
#[module]
pub struct BotModel;

#[module]
impl BotModel {
    /// Opens `bot`'s model picker and reads its profile.
    pub fn open(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        open_picker(uuid(&bot, "bot")?)
    }

    /// Closes one page of the picker; the last forgets the choice.
    pub fn close(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let bot = uuid(&bot, "bot")?;
        if let Ok(picker) = picker(bot) {
            let left = picker.open.get().saturating_sub(1);
            picker.open.set(left);
            if left == 0 {
                PICKERS.with(|p| p.borrow_mut().remove(&bot));
                picker.owner.dispose();
            }
        }
        Ok(())
    }

    /// The picker, live.
    pub fn state(bot: String, cx: &mut ModuleCx) -> Result<Memo<ModelState>, String> {
        let _ = cx;
        Ok(picker(uuid(&bot, "bot")?)?.state)
    }

    /// Picks an option of a list (`"provider"`, `"model"`, `"effort"` or
    /// `"speed"`); each keeps the rest of the profile when the provider
    /// still offers it.
    pub fn pick(bot: String, list: String, id: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let picker = picker(uuid(&bot, "bot")?)?;
        let Some(info) = untracked(|| picker.load.get()) else {
            return Ok(());
        };
        let choice = picker.choice;
        let current = choice.get_untracked();
        let provider_of = |provider: &str| {
            info.providers
                .iter()
                .find(|p| p.state.id == provider)
                .filter(|p| p.state.cli_available)
        };
        match list.as_str() {
            "provider" => {
                if let Some(next) = provider_of(&id).and_then(|p| p.choice(current.as_ref())) {
                    choice.set(Some(next));
                }
            }
            "model" => {
                let Some(mut next) = current else {
                    return Ok(());
                };
                let Some(provider) = provider_of(&next.provider_id) else {
                    return Ok(());
                };
                next.model = id;
                choice.set(provider.choice(Some(&next)));
            }
            "effort" | "speed" => {
                let Some(mut next) = current else {
                    return Ok(());
                };
                if provider_of(&next.provider_id).is_none() {
                    return Ok(());
                }
                if list == "effort" {
                    next.reasoning_effort = id;
                } else {
                    next.service_tier = id;
                }
                choice.set(Some(next));
            }
            other => return Err(format!("{other} is not a list of the picker.")),
        }
        Ok(())
    }

    /// Saves the choice to the bot. A save whose outcome is unknown checks
    /// the server first, so it neither repeats nor overwrites a change made
    /// on another device. Whether it saved: then close the page.
    pub async fn save(bot: String) -> Result<bool, String> {
        let bot = uuid(&bot, "bot")?;
        let picker = picker(bot)?;
        let Some(picked) = picker.choice.get_untracked() else {
            return Ok(false);
        };
        if !picker.ready.get_untracked() {
            return Ok(false);
        }
        let save = picker.save;
        let load = picker.load;
        let choice = picker.choice;
        // The page may close before the answer comes.
        let owner = picker.owner;
        let retry = save.with_untracked(|r| r.unconfirmed_op() == Some(&picked));
        let loaded = untracked(|| load.get()).and_then(|info| info.saved);
        let client = session::server_checked()?.client.clone();
        let retried = picked.clone();
        let saved = submit_and_wait(
            save,
            picked,
            move |picked| model::save(client, bot, picked, retry, loaded),
            move |found| match found {
                Reconciled::Saved(saved) => {
                    save.try_set(Request::Idle);
                    if let Some(info) = owner.is_live().then(|| untracked(|| load.get())).flatten()
                    {
                        load.mutate(ProfileInfo {
                            saved: Some(saved),
                            ..info
                        });
                    }
                    true
                }
                Reconciled::Changed(latest) => {
                    save.try_set(Request::Failed(model::CHANGED_ELSEWHERE.into()));
                    if let Some(info) = owner.is_live().then(|| untracked(|| load.get())).flatten()
                    {
                        choice.set(model::shown(&info.providers, latest.as_ref()));
                        load.mutate(ProfileInfo {
                            saved: latest,
                            ..info
                        });
                    }
                    false
                }
                Reconciled::Unread(error) => {
                    save.try_set(Request::Unconfirmed { op: retried, error });
                    false
                }
                Reconciled::Unchanged => false,
            },
        )
        .await;
        Ok(saved == Some(true))
    }
}

/// Closes every details page and model picker, as a switch of servers
/// does. Their TSX pages close with the old server's screens; a late
/// `close` then finds nothing.
pub(super) fn close_all() {
    let pages: Vec<_> = PAGES.with(|pages| pages.borrow_mut().drain().collect());
    for (_, page) in pages {
        page.owner.dispose();
    }
    let pickers: Vec<_> = PICKERS.with(|pickers| pickers.borrow_mut().drain().collect());
    for (_, picker) in pickers {
        picker.owner.dispose();
    }
}

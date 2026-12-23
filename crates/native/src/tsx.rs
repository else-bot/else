//! What TSX imports from `else-native`: the saved servers, the connected
//! server's state as accessors, and the calls that change them. The state
//! stays in Rust ([`crate::session`]); TSX reads its signals.

use chrono::Utc;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::bots::{BotRow, Kind, Line, ListStyle, Status, Subtitle};
use crate::ids::parse_id;
use crate::server::{Origin, Profile};
use crate::session::{self, Link, LiveState};
use else_wire::bots::Bot;

/// A server saved on this device.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ServerItem {
    /// Its origin (`http://100.93.170.39:7878`).
    pub origin: String,
    /// How the app names it: its host and port, without the scheme.
    pub label: String,
    /// It is the one in use.
    pub active: bool,
}

/// The server in use and its live connection.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LinkState {
    /// The connected server's origin; none before one is added.
    pub origin: Option<String>,
    /// How the app names it (`127.0.0.1:7878`).
    pub host: Option<String>,
    /// Changes with each session with a server, even the same one added
    /// again with a new key: what to rebuild the screens on.
    pub session: u32,
    /// `"connecting"`, `"live"`, `"offline"` or `"unauthorized"`.
    pub live: String,
    /// Why it is offline.
    pub problem: Option<String>,
}

/// One bot as the bot list shows it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotItem {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// The line under its name: what it waits for, "Working…", a problem or
    /// its newest reply.
    pub subtitle: String,
    /// It waits on the owner.
    pub needs_you: bool,
    /// What it waits for (`"answer"`, `"approval"`, `"takeover"`,
    /// `"credentials"`), empty while it does not wait on the owner.
    pub need: String,
    /// That in words ("Needs approval"), empty while it does not wait.
    pub need_label: String,
    /// How long it has waited on the owner ("25d"), empty while it does not
    /// wait, when the server does not say since when, and for the main bot.
    pub waited: String,
    /// Its last reply failed or its outcome is unknown.
    pub problem: bool,
    /// It is the server's main bot, which cannot be deleted.
    pub main: bool,
    /// It is replying.
    pub working: bool,
    /// Its newest reply is unread (never for a muted bot).
    pub unread: bool,
    /// The owner has read it all, muted or not: what "Mark as Read" or
    /// "Mark as Unread" offers.
    pub read: bool,
    /// The owner muted it.
    pub muted: bool,
    /// When its newest message came, as the list labels it ("09:41",
    /// "Yesterday"); empty before its first.
    pub time: String,
    /// Its avatar's shape, as the server names it (`"star"`).
    pub avatar_shape: String,
    /// Its avatar's color, as the server names it (`"blue"`).
    pub avatar_color: String,
    /// The desktop sidebar's line under its name, by kind (`"waiting"`,
    /// `"stopping"`, `"deleting"`; see [`Kind::name`]), which picks its
    /// icon and tone.
    pub status: String,
    /// That line's words ("Waiting for Dev · 3 tasks", "Last known ·
    /// Working" while disconnected).
    pub status_text: String,
    /// What the conversation's header says under its name ("Main
    /// assistant", "Waiting on 2 jobs").
    pub header_status: String,
    /// The faces of the bots it waits on, before its status: at most three.
    pub waiting_on: Vec<Face>,
    /// The eye's label beside its name ("Watching 2 things"); empty while
    /// it watches nothing.
    pub watching: String,
    /// It is being deleted: its row stays, dimmed, and takes no clicks.
    pub deleting: bool,
    /// It works while the connection is up: the dots and the moving face.
    pub busy: bool,
}

/// The conversation's pane while no bot is selected, as the GPUI app says
/// it: Create bot once the list is in.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct NoConversation {
    pub message: String,
    /// Offer Create bot.
    pub create: bool,
}

impl NoConversation {
    fn of(live: &LiveState, loaded: bool) -> Self {
        let message = match live {
            LiveState::Live if loaded => "Create a bot to start a conversation.",
            LiveState::Live => "Loading bots…",
            LiveState::Unauthorized => "Open Settings to fix the server address or owner key.",
            LiveState::Connecting | LiveState::Offline(_) => "Waiting for the API…",
        };
        Self {
            message: message.to_owned(),
            create: *live == LiveState::Live && loaded,
        }
    }
}

/// A bot's face in a row of faces.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Face {
    pub id: String,
    pub avatar_shape: String,
    pub avatar_color: String,
}

/// What a bot item reads besides its row: the list, the live connection
/// and the stops this app sent.
struct RowCx<'a> {
    bots: &'a [Bot],
    main: Option<Uuid>,
    connected: bool,
    stops: &'a session::StopsSent,
}

impl BotItem {
    fn of(row: &BotRow, cx: &RowCx) -> Self {
        let main = cx.main;
        let bot = cx.bots.iter().find(|b| b.id == row.id);
        let subtitle = bot.map(|bot| Subtitle::new(bot, cx.connected, cx.stops.stopping(bot)));
        let kind = subtitle.as_ref().map(|s| s.kind);
        // A bot parked on others shows since when, as one waiting on the owner.
        let parked_since = bot
            .filter(|_| kind == Some(Kind::Waiting))
            .and_then(|b| b.activity.as_ref()?.waiting_on.as_ref())
            .map(|w| w.since);
        Self {
            status: kind.map(Kind::name).unwrap_or_default().to_owned(),
            status_text: subtitle
                .as_ref()
                .map(Subtitle::row_text)
                .unwrap_or_default(),
            header_status: bot
                .map(|b| crate::bots::header_status(b, main == Some(b.id)))
                .unwrap_or_default(),
            waiting_on: bot
                .map(|b| crate::bots::waited_on(b, cx.bots))
                .unwrap_or_default()
                .into_iter()
                .map(|face| Face {
                    id: face.id.to_string(),
                    avatar_shape: wire_name(&face.avatar.shape),
                    avatar_color: wire_name(&face.avatar.color),
                })
                .collect(),
            watching: crate::bots::watching_label(bot.map_or(0, |b| b.watching)),
            deleting: bot.is_some_and(|b| !b.is_active()),
            busy: kind == Some(Kind::Working) && cx.connected,
            id: row.id.to_string(),
            name: row.name.clone(),
            subtitle: row.subtitle(),
            needs_you: row.needs_you(),
            need: row
                .need()
                .map(|need| need.name().to_owned())
                .unwrap_or_default(),
            need_label: row
                .need()
                .map(|need| need.label().to_owned())
                .unwrap_or_default(),
            waited: row
                .waiting_since
                .or(parked_since)
                .filter(|_| main != Some(row.id))
                .map(|since| crate::bots::waited(since, Utc::now()))
                .unwrap_or_default(),
            problem: matches!(row.status, Status::Problem(_)),
            main: main == Some(row.id),
            working: row.status == Status::Working,
            unread: row.unread,
            read: row.reading == crate::bots::Reading::Read,
            muted: row.muted,
            time: row
                .last_message_at
                .map(|at| crate::bots::time_label(at, Utc::now()))
                .unwrap_or_default(),
            avatar_shape: wire_name(&row.avatar.shape),
            avatar_color: wire_name(&row.avatar.color),
        }
    }
}

/// A section's header in the bot list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SectionItem {
    /// Its title ("Waiting on you", a category's name, "Other").
    pub title: String,
    /// How many bots it holds.
    pub count: u32,
    /// A tap folds it away (categories, not the waiting section).
    pub collapsible: bool,
    /// It is folded away.
    pub collapsed: bool,
    /// What `toggleSection` takes for it.
    pub section: String,
}

/// One line of the bot list: a section's header or a bot.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotLine {
    /// Unique in the list; a waiting bot also shows in its category, under
    /// another key.
    pub key: String,
    /// The header, for a header's line.
    pub header: Option<SectionItem>,
    /// The bot, for a bot's line.
    pub bot: Option<BotItem>,
    /// The category a bot dropped on this line moves to ("" for
    /// Unassigned): a category's header and the bots under it. None for
    /// the main bot, the waiting section and a list without categories.
    pub drop_category: Option<String>,
    /// An open category without bots ("No bots"), in the sidebar.
    pub empty: bool,
}

/// The bot list as the phone and the desktop's sidebar lay it out.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotList {
    /// The server sent its list.
    pub loaded: bool,
    /// What the search holds.
    pub query: String,
    /// A search is narrowing the list.
    pub searching: bool,
    /// Its lines: the main bot, the waiting ones, then each category; or
    /// the bots the search found.
    pub lines: Vec<BotLine>,
}

/// The list's search, for the server in use; its folded sections are the
/// server's layout ([`crate::layout`]).
#[derive(Debug, Clone, Default, PartialEq)]
struct ListView {
    query: String,
}

fn list_view() -> Signal<ListView> {
    global::<ListView>()
}

/// Forgets the list's search: another server opened.
pub(crate) fn reset_list_view() {
    list_view().set(ListView::default());
}

/// What `toggleSection` names a section by: its category, or `""` for the
/// bots in none.
fn section_key(category: Option<Uuid>) -> String {
    category.map(|id| id.to_string()).unwrap_or_default()
}

/// The last bot deleted while the app had it open, from this device or
/// another: screens of that bot close.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Deletion {
    /// The bot; none before the first.
    pub bot: Option<String>,
    /// Counts deletions, so the same bot deleted twice is seen twice.
    pub serial: u32,
}

fn deletions() -> Signal<Deletion> {
    global::<Deletion>()
}

/// How the server spells a unit enum such as an avatar's shape.
pub(crate) fn wire_name(value: &impl serde::Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// The connection to an else.bot server: saved servers, the live
/// connection, and the bot list. The server in use keeps its live
/// connection until another one is used or it is removed.
#[module]
pub struct Session;

#[module]
impl Session {
    /// The servers saved on this device, in the order they were added.
    pub fn servers(_cx: &mut ModuleCx) -> Vec<ServerItem> {
        let saved = Profile::list();
        saved
            .origins
            .iter()
            .map(|origin| ServerItem {
                origin: origin.clone(),
                label: Origin::parse(origin)
                    .map(|o| o.display().to_owned())
                    .unwrap_or_else(|_| origin.clone()),
                active: saved.active.as_deref() == Some(origin.as_str()),
            })
            .collect()
    }

    /// Opens the saved server in use at launch; whether one was saved.
    /// Rejects when the desktop's registry cannot be read.
    pub fn resume(_cx: &mut ModuleCx) -> Result<bool, String> {
        match Profile::load()? {
            Some(profile) => session::resume(profile).map(|()| true),
            None => Ok(false),
        }
    }

    /// The desktop's profile path (`…/desktop.json`) for this process: an
    /// installation's `config/desktop.json`, else the one its environment
    /// names. The desktop app passes it to `useRegistry`.
    pub fn desktop_profile(_cx: &mut ModuleCx) -> Result<String, String> {
        crate::server::desktop_profile().map(|path| path.display().to_string())
    }

    /// Keeps the servers in the desktop's registry beside `profile` (a
    /// `desktop.json` path, from `desktopProfile`), shared with the GPUI
    /// desktop app, instead of the app's storage. Call it before `resume`;
    /// refused once a server is open from elsewhere.
    pub fn use_registry(profile: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let path = std::path::PathBuf::from(&profile);
        if !path.is_absolute() {
            return Err(format!(
                "The desktop profile {profile} must be an absolute path."
            ));
        }
        crate::server::use_registry(&path)
    }

    /// Checks an address and owner key against the server without saving
    /// anything; rejects with what is wrong. Then `useServer` saves it.
    pub async fn check_server(address: String, key: String) -> Result<(), String> {
        session::check_server(&address, &key).await.map(drop)
    }

    /// Saves a server `checkServer` accepted and switches to it; its live
    /// connection starts, and the previous server's ends.
    pub fn use_server(address: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        session::connect(Profile::parse(&address, &key)?)?;
        list_view().set(ListView::default());
        Ok(())
    }

    /// Switches to another saved server.
    pub fn switch_to(origin: String, _cx: &mut ModuleCx) -> Result<(), String> {
        session::switch(&origin)?;
        list_view().set(ListView::default());
        Ok(())
    }

    /// Removes the server in use, its downloaded files and its key, then
    /// opens the next saved server, if any; the removed server's origin.
    pub fn disconnect(_cx: &mut ModuleCx) -> Result<String, String> {
        session::current()?;
        let origin = session::disconnect();
        list_view().set(ListView::default());
        Ok(origin)
    }

    /// Loads the bot list again; resolves once it has loaded or failed.
    pub async fn refresh() -> Result<(), String> {
        session::refresh_bots_now().await
    }

    /// The server in use and its live connection, live.
    pub fn link(_cx: &mut ModuleCx) -> Memo<LinkState> {
        computed(|| {
            let (origin, host, id) = match session::link().get() {
                Link::Connected(server) => (
                    Some(server.profile.origin.as_str().to_owned()),
                    Some(server.profile.origin.display().to_owned()),
                    server.id,
                ),
                Link::None => (None, None, 0),
            };
            let (live, problem) = match session::live_state().get() {
                LiveState::Connecting => ("connecting", None),
                LiveState::Live => ("live", None),
                LiveState::Offline(reason) => ("offline", Some(reason)),
                LiveState::Unauthorized => ("unauthorized", None),
            };
            LinkState {
                origin,
                host,
                session: id,
                live: live.to_owned(),
                problem,
            }
        })
    }

    /// The bots in the server's order, live; a bot being deleted is left
    /// out.
    pub fn bots(_cx: &mut ModuleCx) -> Memo<Vec<BotItem>> {
        computed(|| {
            session::bots().with(|bots| {
                let stops = session::stops_sent().get();
                let cx = RowCx {
                    bots: &bots.list,
                    main: bots.default_bot_id,
                    connected: session::live_state().get() == LiveState::Live,
                    stops: &stops,
                };
                bots.list
                    .iter()
                    .filter(|bot| bot.is_active())
                    .map(|bot| BotItem::of(&BotRow::of(bot), &cx))
                    .collect()
            })
        })
    }

    /// What the conversation's pane says while no bot is selected, live.
    pub fn no_conversation(_cx: &mut ModuleCx) -> Memo<NoConversation> {
        computed(|| {
            let loaded = session::bots().with(|bots| bots.loaded);
            NoConversation::of(&session::live_state().get(), loaded)
        })
    }

    /// The bots deleted while the app had them open, live: close their
    /// screens on each change.
    pub fn deletions(_cx: &mut ModuleCx) -> Memo<Deletion> {
        session::on_bot_deleted(|bot| {
            deletions().update(|d| {
                d.bot = Some(bot.to_string());
                d.serial += 1;
            });
        });
        computed(|| deletions().get())
    }

    /// The bot list laid out in sections, or narrowed by the search, live.
    pub fn bot_list(_cx: &mut ModuleCx) -> Memo<BotList> {
        computed(|| bot_list(ListStyle::Phone))
    }

    /// The bot list as the desktop's sidebar lays it out, live: "Needs you"
    /// above the categories, bots being deleted kept, and "No bots" in an
    /// open empty category.
    pub fn sidebar(_cx: &mut ModuleCx) -> Memo<BotList> {
        computed(|| bot_list(ListStyle::Sidebar))
    }

    /// Narrows the bot list to the bots whose name holds `query`; empty
    /// shows them all again.
    pub fn search(query: String, _cx: &mut ModuleCx) {
        list_view().update(|view| view.query = query);
    }

    /// Folds a category's section away, or opens it again; `section` is
    /// its header's `section`.
    pub fn toggle_section(section: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let category = match section.as_str() {
            "" => None,
            id => Some(Uuid::parse_str(id).map_err(|_| format!("{id} is not a category."))?),
        };
        crate::layout::toggle_collapsed(category);
        Ok(())
    }

    /// Marks a bot read (through its newest reply), or unread.
    pub async fn set_read(bot: String, read: bool) -> Result<(), String> {
        session::set_read(parse_id(&bot, "bot")?, read).await
    }

    /// Mutes or unmutes a bot.
    pub async fn set_muted(bot: String, muted: bool) -> Result<(), String> {
        session::set_muted(parse_id(&bot, "bot")?, muted).await
    }

    /// Deletes a bot on the server. Its work stops and it leaves the list;
    /// its history, memory and files are kept.
    pub async fn delete_bot(bot: String) -> Result<(), String> {
        session::delete_bot(parse_id(&bot, "bot")?).await
    }
}

/// The bot list in `style`, or the bots the search found.
fn bot_list(style: ListStyle) -> BotList {
    let view = list_view().get();
    let collapsed = crate::layout::collapsed();
    let searching = !view.query.trim().is_empty();
    let stops = session::stops_sent().get();
    let connected = session::live_state().get() == LiveState::Live;
    session::bots().with(|bots| {
        let lines = if searching {
            crate::bots::found(&bots.list, bots.default_bot_id, &view.query)
        } else {
            crate::bots::lines(
                &bots.list,
                &bots.categories,
                bots.default_bot_id,
                &collapsed,
                style,
            )
        };
        let cx = RowCx {
            bots: &bots.list,
            main: bots.default_bot_id,
            connected,
            stops: &stops,
        };
        BotList {
            loaded: bots.loaded,
            query: view.query.clone(),
            searching,
            lines: lines
                .into_iter()
                .map(|line| match line {
                    Line::Header {
                        key,
                        category,
                        title,
                        count,
                        collapsible,
                    } => BotLine {
                        // The waiting section is no category.
                        drop_category: collapsible.then(|| section_key(category)),
                        key,
                        header: Some(SectionItem {
                            title,
                            count: count as u32,
                            collapsible,
                            collapsed: collapsed.contains(&category),
                            section: section_key(category),
                        }),
                        bot: None,
                        empty: false,
                    },
                    Line::Bot { key, row, group } => BotLine {
                        key,
                        header: None,
                        drop_category: group.map(section_key),
                        bot: Some(BotItem::of(&row, &cx)),
                        empty: false,
                    },
                    Line::Empty { key, category } => BotLine {
                        key,
                        header: None,
                        drop_category: Some(section_key(Some(category))),
                        bot: None,
                        empty: true,
                    },
                })
                .collect(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_bot_selected_the_pane_says_what_the_connection_allows() {
        let pane = |live: LiveState, loaded| {
            let pane = NoConversation::of(&live, loaded);
            (pane.message, pane.create)
        };
        assert_eq!(
            pane(LiveState::Live, true),
            ("Create a bot to start a conversation.".into(), true)
        );
        assert_eq!(
            pane(LiveState::Live, false),
            ("Loading bots…".into(), false)
        );
        assert_eq!(
            pane(LiveState::Unauthorized, true),
            (
                "Open Settings to fix the server address or owner key.".into(),
                false
            )
        );
        for live in [LiveState::Connecting, LiveState::Offline("down".into())] {
            assert_eq!(pane(live, true), ("Waiting for the API…".into(), false));
        }
    }
}

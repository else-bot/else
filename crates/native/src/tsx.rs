//! What TSX imports from `else-native`: the saved servers, the connected
//! server's state as accessors, and the calls that change them. The state
//! stays in Rust ([`crate::session`]), so Rust and TSX screens read the
//! same signals.

use std::collections::HashSet;

use chrono::Utc;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::bots::{BotRow, Line, Status};
use crate::server::{Origin, Profile};
use crate::session::{self, Link, LiveState};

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
}

impl BotItem {
    fn of(row: &BotRow, main: Option<Uuid>) -> Self {
        Self {
            id: row.id.to_string(),
            name: row.name.clone(),
            subtitle: row.subtitle(),
            needs_you: row.needs_you(),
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

/// The list's search and folded sections, for the server in use.
#[derive(Debug, Clone, Default, PartialEq)]
struct ListView {
    query: String,
    collapsed: HashSet<Option<Uuid>>,
}

fn list_view() -> Signal<ListView> {
    global::<ListView>()
}

/// What `toggleSection` names a section by: its category, or `""` for the
/// bots in none.
fn section_key(category: Option<Uuid>) -> String {
    category.map(|id| id.to_string()).unwrap_or_default()
}

fn bot_id(id: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a bot id."))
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
    pub fn servers(cx: &mut ModuleCx) -> Vec<ServerItem> {
        let _ = cx;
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
    pub fn resume(cx: &mut ModuleCx) -> Result<bool, String> {
        let _ = cx;
        match Profile::load() {
            Some(profile) => session::resume(profile).map(|()| true),
            None => Ok(false),
        }
    }

    /// Checks an address and owner key against the server without saving
    /// anything; rejects with what is wrong. Then `useServer` saves it.
    pub async fn check_server(address: String, key: String) -> Result<(), String> {
        session::check_server(&address, &key).await.map(drop)
    }

    /// Saves a server `checkServer` accepted and switches to it; its live
    /// connection starts, and the previous server's ends.
    pub fn use_server(address: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        session::connect(Profile::parse(&address, &key)?)?;
        list_view().set(ListView::default());
        Ok(())
    }

    /// Switches to another saved server.
    pub fn switch_to(origin: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        session::switch(&origin)?;
        list_view().set(ListView::default());
        Ok(())
    }

    /// Removes the server in use, its downloaded files and its key, then
    /// opens the next saved server, if any; the removed server's origin.
    pub fn disconnect(cx: &mut ModuleCx) -> Result<String, String> {
        let _ = cx;
        connected()?;
        let origin = session::disconnect();
        list_view().set(ListView::default());
        Ok(origin)
    }

    /// Loads the bot list again; resolves once it has loaded or failed.
    pub async fn refresh() -> Result<(), String> {
        session::refresh_bots_now().await
    }

    /// The server in use and its live connection, live.
    pub fn link(cx: &mut ModuleCx) -> Memo<LinkState> {
        let _ = cx;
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
    pub fn bots(cx: &mut ModuleCx) -> Memo<Vec<BotItem>> {
        let _ = cx;
        computed(|| {
            session::bots().with(|bots| {
                bots.list
                    .iter()
                    .filter(|bot| bot.is_active())
                    .map(|bot| BotItem::of(&BotRow::of(bot), bots.default_bot_id))
                    .collect()
            })
        })
    }

    /// The bots deleted while the app had them open, live: close their
    /// screens on each change.
    pub fn deletions(cx: &mut ModuleCx) -> Memo<Deletion> {
        let _ = cx;
        session::on_bot_deleted(|bot| {
            deletions().update(|d| {
                d.bot = Some(bot.to_string());
                d.serial += 1;
            });
        });
        computed(|| deletions().get())
    }

    /// The bot list laid out in sections, or narrowed by the search, live.
    pub fn bot_list(cx: &mut ModuleCx) -> Memo<BotList> {
        let _ = cx;
        computed(|| {
            let view = list_view().get();
            let searching = !view.query.trim().is_empty();
            session::bots().with(|bots| {
                let lines = if searching {
                    crate::bots::found(&bots.list, bots.default_bot_id, &view.query)
                } else {
                    crate::bots::lines(
                        &bots.list,
                        &bots.categories,
                        bots.default_bot_id,
                        &view.collapsed,
                    )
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
                                key,
                                header: Some(SectionItem {
                                    title,
                                    count: count as u32,
                                    collapsible,
                                    collapsed: view.collapsed.contains(&category),
                                    section: section_key(category),
                                }),
                                bot: None,
                            },
                            Line::Bot { key, row } => BotLine {
                                key,
                                header: None,
                                bot: Some(BotItem::of(&row, bots.default_bot_id)),
                            },
                        })
                        .collect(),
                }
            })
        })
    }

    /// Narrows the bot list to the bots whose name holds `query`; empty
    /// shows them all again.
    pub fn search(query: String, cx: &mut ModuleCx) {
        let _ = cx;
        list_view().update(|view| view.query = query);
    }

    /// Folds a category's section away, or opens it again; `section` is
    /// its header's `section`.
    pub fn toggle_section(section: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let category = match section.as_str() {
            "" => None,
            id => Some(Uuid::parse_str(id).map_err(|_| format!("{id} is not a category."))?),
        };
        list_view().update(|view| {
            if !view.collapsed.remove(&category) {
                view.collapsed.insert(category);
            }
        });
        Ok(())
    }

    /// Marks a bot read (through its newest reply), or unread.
    pub async fn set_read(bot: String, read: bool) -> Result<(), String> {
        session::set_read(bot_id(&bot)?, read).await
    }

    /// Mutes or unmutes a bot.
    pub async fn set_muted(bot: String, muted: bool) -> Result<(), String> {
        session::set_muted(bot_id(&bot)?, muted).await
    }

    /// Deletes a bot on the server. Its work stops and it leaves the list;
    /// its history, memory and files are kept.
    pub async fn delete_bot(bot: String) -> Result<(), String> {
        session::delete_bot(bot_id(&bot)?).await
    }
}

fn connected() -> Result<(), String> {
    match session::link().get_untracked() {
        Link::Connected(_) => Ok(()),
        Link::None => Err("No server is connected.".into()),
    }
}

/// One value of a secret: its variable and what the owner typed.
#[derive(Clone, Default, PartialEq, JsObject)]
pub struct SecretValue {
    /// The variable.
    pub name: String,
    /// Its value.
    pub value: String,
}

impl std::fmt::Debug for SecretValue {
    // A value never prints.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretValue")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Open chats: their transcript, composer and actions, by bot. Open one
/// when its page shows and close it when the page goes; pages of one bot
/// share it.
#[module]
pub struct Chats;

fn uuid(id: &str, what: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a {what} id."))
}

#[module]
impl Chats {
    /// Opens `bot`'s chat: loads its newest page, follows it live and keeps
    /// it read while it is open.
    pub fn open(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::open(bot_id(&bot)?)
    }

    /// Closes one page of `bot`'s chat; the last closes the chat.
    pub fn close(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::close(bot_id(&bot)?);
        Ok(())
    }

    /// The chat's transcript and composer, live.
    pub fn state(bot: String, cx: &mut ModuleCx) -> Result<Memo<crate::room::ChatState>, String> {
        let _ = cx;
        crate::room::state(bot_id(&bot)?)
    }

    /// Sends `text` with the files picked, replying to the quoted message;
    /// whether the server took it. Clear the field only then, unless the
    /// owner typed meanwhile: a refused or lost message keeps its words.
    pub async fn send(bot: String, text: String) -> Result<bool, String> {
        crate::room::send(bot_id(&bot)?, text).await
    }

    /// The owner changed the message: forgets why the last send failed.
    pub fn edited(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::edited(bot_id(&bot)?)
    }

    /// Stops the bot's turn at work.
    pub async fn stop(bot: String) -> Result<(), String> {
        crate::room::stop(bot_id(&bot)?).await
    }

    /// Replies to message `item` with the next message; none drops the
    /// reply.
    pub fn reply_to(bot: String, item: Option<String>, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let item = item.map(|id| uuid(&id, "message")).transpose()?;
        crate::room::reply_to(bot_id(&bot)?, item)
    }

    /// Reacts to the bot's message `item`: thumbs up, or down.
    pub async fn react(bot: String, item: String, up: bool) -> Result<(), String> {
        crate::room::react(bot_id(&bot)?, uuid(&item, "message")?, up).await
    }

    /// Runs a failed turn again; `attempt` is the attempt that failed.
    pub fn retry(bot: String, turn: String, attempt: f64, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::retry(bot_id(&bot)?, uuid(&turn, "turn")?, attempt as i64)
    }

    /// Loads the page before the oldest loaded message.
    pub fn load_older(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::load_older(bot_id(&bot)?)
    }

    /// Picks photos (`"photos"`) or files (`"files"`) for the next message
    /// and uploads them at once.
    pub async fn attach(bot: String, from: String) -> Result<(), String> {
        crate::room::attach(bot_id(&bot)?, from).await
    }

    /// Uploads a picked file that failed again.
    pub fn retry_upload(bot: String, file: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::retry_upload(bot_id(&bot)?, uuid(&file, "file")?)
    }

    /// Takes a picked file out of the next message.
    pub fn remove_file(bot: String, file: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::remove_file(bot_id(&bot)?, uuid(&file, "file")?)
    }

    /// Where a file of the chat is kept on the device, fetched first: for a
    /// thumbnail or the share sheet.
    pub async fn local_file(bot: String, file: String) -> Result<String, String> {
        crate::room::local_file(bot_id(&bot)?, uuid(&file, "file")?).await
    }

    /// Opens a file of the chat in the share sheet, where Quick Look,
    /// Files and other apps take it; fetched first.
    pub async fn share_file(bot: String, file: String) -> Result<(), String> {
        let bot = bot_id(&bot)?;
        let server = session::server_checked()?;
        let path = crate::room::local_file(bot, uuid(&file, "file")?).await?;
        // A slow download for a server switched away from, or a chat closed
        // meanwhile, opens nothing over what shows now.
        if !session::is_current_server(&server) || crate::room::chat(bot).is_err() {
            return Ok(());
        }
        // From Rust, as the Rust chat opens it: the app's cache is not a
        // folder TSX may hand to the share sheet.
        let _ = nsh_extra::share::show(nsh_extra::share::ShareRequest::new().file(path)).await;
        Ok(())
    }

    /// Answers a question card (`key`) with the choices picked: one,
    /// unless it takes several.
    pub fn answer_question(
        bot: String,
        key: String,
        choices: Vec<String>,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        crate::room::answer_question(bot_id(&bot)?, &key, choices)
    }

    /// Sends a draft card's draft as it is shown: approves it, or once its
    /// turn has ended asks the bot in the chat to send it. Confirm first.
    pub fn send_draft(
        bot: String,
        key: String,
        version: f64,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        crate::room::send_draft(bot_id(&bot)?, &key, version as i64)
    }

    /// Discards a draft card's draft.
    pub fn discard_draft(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::discard_draft(bot_id(&bot)?, &key)
    }

    /// Saves the owner's edits to a draft; whether there was anything to
    /// save. The card shows the new version once the server has it.
    pub fn edit_draft(
        bot: String,
        key: String,
        version: f64,
        subject: Option<String>,
        body: String,
        cx: &mut ModuleCx,
    ) -> Result<bool, String> {
        let _ = cx;
        crate::room::edit_draft(bot_id(&bot)?, &key, version as i64, subject, body)
    }

    /// Forgets a card's last request, as Cancel in its editor does.
    pub fn reset_card(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::reset_card(bot_id(&bot)?, &key)
    }

    /// Saves a secret card's values in the server's vault, or declines it
    /// with none. The card keeps no copy of them.
    pub fn answer_secret(
        bot: String,
        key: String,
        values: Option<Vec<SecretValue>>,
        cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let _ = cx;
        let values = values.map(|values| {
            values
                .into_iter()
                .map(|v| (v.name, v.value))
                .collect::<std::collections::BTreeMap<_, _>>()
        });
        crate::room::answer_secret(bot_id(&bot)?, &key, values)
    }

    /// Marks a notice card handled.
    pub fn dismiss_notice(bot: String, key: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        crate::room::dismiss_notice(bot_id(&bot)?, &key)
    }

    /// Replies to a notice card with `words`, quoting it; a reply whose
    /// answer was lost is sent again as it was.
    pub async fn reply_notice(bot: String, key: String, words: String) -> Result<bool, String> {
        crate::room::reply_notice(bot_id(&bot)?, key, words).await
    }

    /// The bots offered for the mention typed at the caret (`start` to
    /// `end`, UTF-16 units) of `text`, at most five.
    pub fn mention_offers(
        text: String,
        start: f64,
        end: f64,
        cx: &mut ModuleCx,
    ) -> Vec<crate::room::MentionOffer> {
        let _ = cx;
        crate::room::mention_offers(&text, start as u32, end as u32)
    }

    /// `text` with `bot`'s name in place of the mention typed at the caret,
    /// and where the caret goes; none when the field no longer offers it.
    pub fn pick_mention(
        text: String,
        start: f64,
        end: f64,
        bot: String,
        cx: &mut ModuleCx,
    ) -> Result<Option<crate::room::Picked>, String> {
        let _ = cx;
        Ok(crate::room::pick_mention(
            &text,
            start as u32,
            end as u32,
            bot_id(&bot)?,
        ))
    }
}

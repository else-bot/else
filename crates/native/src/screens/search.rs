//! Searching one bot's chat: the server's matches, newest first, each with
//! who wrote it and its text; a match opens among its neighbours, as iOS
//! Messages shows a search result in context.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use else_wire::conversation::SearchHit;
use else_wire::items::{Item, ItemKind};
use futures_util::future::join_all;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::Client;
use crate::session;

/// The most matches listed; the footer says how many there are.
pub const SHOWN: usize = 30;
/// Messages shown on each side of a match. A window's `older` counts the
/// match itself.
pub const AROUND: i64 = 6;

/// A match as the list shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub hit: SearchHit,
    pub item: Result<Item, String>,
}

impl Found {
    /// Who wrote it and its text on one line; for a message that could not
    /// be fetched, "Message" and why.
    pub fn title_and_snippet(&self) -> (String, String) {
        match &self.item {
            Ok(item) => (who(item).to_owned(), one_line(&item.text)),
            Err(err) => ("Message".to_owned(), err.clone()),
        }
    }
}

/// What the search found, or why it couldn't.
#[derive(Debug, Clone, PartialEq)]
pub enum Results {
    Idle,
    Searching,
    /// `total` is how many messages match.
    Found {
        total: usize,
        found: Vec<Found>,
    },
    Failed(String),
}

impl Results {
    /// The line shown in place of matches, when there are none to list.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Idle => Some("Search this chat's messages.".into()),
            Self::Searching => Some("Searching…".into()),
            Self::Failed(message) => Some(message.clone()),
            Self::Found { total: 0, .. } => Some("No messages match.".into()),
            Self::Found { .. } => None,
        }
    }

    /// The matches' section title.
    pub fn header(&self) -> Option<&'static str> {
        match self {
            Self::Found { total: 1, .. } => Some("1 match"),
            Self::Found { total: 1.., .. } => Some("Matches"),
            _ => None,
        }
    }

    /// The note under the matches when more match than are listed.
    pub fn footer(&self) -> Option<String> {
        match self {
            Self::Found { total, found } if *total > found.len() => {
                Some(format!("Showing the newest {} of {total}.", found.len()))
            }
            _ => None,
        }
    }
}

/// Who wrote a message, as a match names it.
pub fn who(item: &Item) -> &'static str {
    match item.kind {
        ItemKind::User => "You",
        ItemKind::Assistant => "Bot",
        _ => "Note",
    }
}

/// What the owner wrote, without the quote a reply carries.
pub fn shown(text: &str) -> &str {
    else_client::reply::Replying::parse(text).map_or(text, |read| read.body)
}

/// The text on one line.
pub fn one_line(text: &str) -> String {
    shown(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The match's own message: a window's `older` counts the anchor.
async fn item_of(client: Arc<Client>, bot: Uuid, hit: &SearchHit) -> Result<Item, String> {
    let window = client
        .window(bot, hit.seq, (1, 0), (None, None))
        .await
        .map_err(|err| err.to_string())?;
    window
        .items
        .into_iter()
        .find(|item| item.id == hit.item_id)
        .ok_or_else(|| "This message is no longer shown.".to_owned())
}

/// Searches `bot`'s chat for `wanted` and fetches the newest matches.
pub async fn find(client: Arc<Client>, bot: Uuid, wanted: String) -> Results {
    match client.clone().search(bot, wanted).await {
        Ok(hits) => {
            // Matching messages; the server's `total` counts occurrences.
            let messages = hits.hits.len();
            let shown: Vec<SearchHit> = hits.hits.into_iter().take(SHOWN).collect();
            let items = join_all(shown.iter().map(|hit| item_of(client.clone(), bot, hit))).await;
            Results::Found {
                total: messages,
                // A reaction shows as a mark in the chat, so its feedback
                // message is no match to open.
                found: shown
                    .into_iter()
                    .zip(items)
                    .filter(|(_, item)| !item.as_ref().is_ok_and(|i| i.reaction.is_some()))
                    .map(|(hit, item)| Found { hit, item })
                    .collect(),
            }
        }
        Err(err) => Results::Failed(err.to_string()),
    }
}

/// The messages around a match.
pub async fn around(client: Arc<Client>, bot: Uuid, hit: SearchHit) -> Result<Vec<Item>, String> {
    client
        .window(bot, hit.seq, (AROUND + 1, AROUND), (None, None))
        .await
        .map(|window| window.items)
        .map_err(|err| err.to_string())
}

/// The messages a match shows among, and where the match is in them.
/// Reactions show as marks in the chat, not as messages.
pub fn in_context(items: Vec<Item>, matched: Uuid) -> Result<(Vec<Item>, usize), String> {
    let items: Vec<Item> = items
        .into_iter()
        .filter(|item| !item.text.trim().is_empty() && item.reaction.is_none())
        .collect();
    let at = items
        .iter()
        .position(|item| item.id == matched)
        .ok_or_else(|| "This message is no longer shown.".to_owned())?;
    Ok((items, at))
}

/// One match in the list.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SearchMatch {
    /// The message's id: what `context` takes, with `seq`.
    pub item: String,
    /// Where it is in the chat.
    pub seq: f64,
    /// Who wrote it: "You", "Bot", "Note", or "Message".
    pub title: String,
    /// Its text on one line, or why it could not be fetched.
    pub snippet: String,
}

/// A search page as it shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SearchView {
    /// What shows in place of matches: the prompt, "Searching…", why it
    /// failed, or "No messages match.".
    pub note: Option<String>,
    /// The matches' section title: "1 match" or "Matches".
    pub header: Option<String>,
    /// The matches, newest first.
    pub matches: Vec<SearchMatch>,
    /// Under them, when more match than are listed.
    pub footer: Option<String>,
}

impl SearchView {
    fn of(results: &Results) -> Self {
        Self {
            note: results.note(),
            header: results.header().map(str::to_owned),
            matches: match results {
                Results::Found { found, .. } => found
                    .iter()
                    .map(|found| {
                        let (title, snippet) = found.title_and_snippet();
                        SearchMatch {
                            item: found.hit.item_id.to_string(),
                            seq: found.hit.seq as f64,
                            title,
                            snippet,
                        }
                    })
                    .collect(),
                _ => Vec::new(),
            },
            footer: results.footer(),
        }
    }
}

/// One message around a match.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ContextMessage {
    /// Its id.
    pub id: String,
    /// The owner wrote it: it shows on the right.
    pub owner: bool,
    /// What it says, without the quote a reply carries.
    pub text: String,
    /// It is the match: it shows ringed.
    pub matched: bool,
}

/// A match among its neighbours.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MatchView {
    /// The messages, oldest first.
    pub messages: Vec<ContextMessage>,
    /// Where the match is in them: the list opens there.
    pub at: u32,
}

/// An open search page: what it found, and its newest search.
struct Page {
    open: Cell<u32>,
    owner: Owner,
    results: Signal<Results>,
    /// Each search supersedes the one before: only the newest lands.
    round: Signal<u64>,
}

thread_local! {
    static PAGES: RefCell<HashMap<Uuid, Rc<Page>>> = RefCell::default();
}

fn page(bot: Uuid) -> Result<Rc<Page>, String> {
    PAGES
        .with(|pages| pages.borrow().get(&bot).cloned())
        .ok_or_else(|| "This search is closed.".to_owned())
}

fn bot_id(id: &str) -> Result<Uuid, String> {
    Uuid::parse_str(id).map_err(|_| format!("{id} is not a bot id."))
}

/// Searching a bot's chat. Open a search when its page shows and close it
/// when the page goes.
#[module]
pub struct Search;

#[module]
impl Search {
    /// Opens a search of `bot`'s chat, or counts one more page of it.
    pub fn open(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let bot = bot_id(&bot)?;
        if let Ok(page) = page(bot) {
            page.open.set(page.open.get() + 1);
            return Ok(());
        }
        // No parent: the page that asked may go before the search does.
        let (_, page) = Owner::detached().run(|| {
            nsh_core::element::create_root(|| Page {
                open: Cell::new(1),
                owner: Owner::current(),
                results: signal(Results::Idle),
                round: signal(0),
            })
        });
        PAGES.with(|pages| pages.borrow_mut().insert(bot, Rc::new(page)));
        Ok(())
    }

    /// Closes one page of `bot`'s search; the last ends it.
    pub fn close(bot: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let bot = bot_id(&bot)?;
        let Ok(page) = page(bot) else { return Ok(()) };
        let left = page.open.get().saturating_sub(1);
        page.open.set(left);
        if left == 0 {
            PAGES.with(|pages| pages.borrow_mut().remove(&bot));
            page.owner.dispose();
        }
        Ok(())
    }

    /// What the search shows, live; its memo ends with the search.
    pub fn view(bot: String, cx: &mut ModuleCx) -> Result<Memo<SearchView>, String> {
        let _ = cx;
        let page = page(bot_id(&bot)?)?;
        let results = page.results;
        Ok(page
            .owner
            .run(move || computed(move || results.with(SearchView::of))))
    }

    /// Searches the chat for `query`; empty clears the matches. A newer
    /// search supersedes this one.
    pub fn find(bot: String, query: String, cx: &mut ModuleCx) -> Result<(), String> {
        let _ = cx;
        let bot = bot_id(&bot)?;
        let page = page(bot)?;
        let wanted = query.trim().to_owned();
        let (results, round) = (page.results, page.round);
        // A new search, even an empty one, makes any earlier one stale.
        let this = round.get_untracked() + 1;
        round.set(this);
        if wanted.is_empty() {
            results.set(Results::Idle);
            return Ok(());
        }
        let server = session::server_checked()?;
        results.set(Results::Searching);
        page.owner.run(|| {
            spawn(async move {
                let outcome = match find(server.client.clone(), bot, wanted).await {
                    Results::Failed(message) => Results::Failed(server.redact(message)),
                    Results::Found { total, found } => Results::Found {
                        total,
                        found: found
                            .into_iter()
                            .map(|f| Found {
                                item: f.item.map_err(|err| server.redact(err)),
                                ..f
                            })
                            .collect(),
                    },
                    other => other,
                };
                if round.try_get() == Some(this) {
                    results.try_set(outcome);
                }
            })
        });
        Ok(())
    }

    /// The match `item` at `seq` of `bot`'s chat among its neighbours;
    /// rejects with why they could not be shown.
    pub async fn context(bot: String, item: String, seq: f64) -> Result<MatchView, String> {
        let bot = bot_id(&bot)?;
        let item = Uuid::parse_str(&item).map_err(|_| format!("{item} is not a message id."))?;
        let hit = SearchHit {
            item_id: item,
            seq: seq as i64,
            count: 0,
        };
        let server = session::server_checked()?;
        let items = around(server.client.clone(), bot, hit)
            .await
            .map_err(|err| server.redact(err))?;
        let (items, at) = in_context(items, item)?;
        Ok(MatchView {
            messages: items
                .iter()
                .map(|it| ContextMessage {
                    id: it.id.to_string(),
                    owner: it.kind == ItemKind::User,
                    text: shown(&it.text).to_owned(),
                    matched: it.id == item,
                })
                .collect(),
            at: at as u32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: ItemKind, text: &str) -> Item {
        let mut item: Item = serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(),
            "seq": 1,
            "turn_id": Uuid::nil(),
            "request_id": null,
            "kind": "user",
            "text": text,
            "provider_id": null,
        }))
        .unwrap();
        item.kind = kind;
        item
    }

    fn hit() -> SearchHit {
        SearchHit {
            item_id: Uuid::nil(),
            seq: 1,
            count: 1,
        }
    }

    #[test]
    fn a_search_says_what_it_found() {
        assert_eq!(
            Results::Idle.note().as_deref(),
            Some("Search this chat's messages.")
        );
        assert_eq!(
            Results::Found {
                total: 0,
                found: vec![]
            }
            .note()
            .as_deref(),
            Some("No messages match.")
        );
        let one = Results::Found {
            total: 1,
            found: vec![Found {
                hit: hit(),
                item: Ok(item(ItemKind::Assistant, "Hello\n  there")),
            }],
        };
        assert_eq!(one.note(), None);
        assert_eq!(one.header(), Some("1 match"));
        assert_eq!(one.footer(), None);
        let view = SearchView::of(&one);
        assert_eq!(
            (
                view.matches[0].title.as_str(),
                view.matches[0].snippet.as_str()
            ),
            ("Bot", "Hello there")
        );
        let more = Results::Found {
            total: 40,
            found: vec![Found {
                hit: hit(),
                item: Err("This message is no longer shown.".into()),
            }],
        };
        assert_eq!(more.header(), Some("Matches"));
        assert_eq!(
            more.footer().as_deref(),
            Some("Showing the newest 1 of 40.")
        );
        assert_eq!(
            SearchView::of(&more).matches[0].title,
            "Message",
            "a match it could not fetch"
        );
    }

    #[test]
    fn a_match_shows_among_its_neighbours_without_empty_messages() {
        let before = item(ItemKind::User, "before");
        let empty = item(ItemKind::Assistant, "  ");
        let matched = item(ItemKind::Assistant, "the match");
        let id = matched.id;
        let (items, at) = in_context(vec![before, empty, matched], id).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(at, 1);
        assert_eq!(
            in_context(vec![], id).unwrap_err(),
            "This message is no longer shown."
        );
    }
}

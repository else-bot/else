//! Searching one bot's chat: the server's matches, newest first, each with
//! who wrote it and its text; a match opens among its neighbours, as iOS
//! Messages shows a search result in context.

use std::sync::Arc;

use else_wire::conversation::{SearchHit, SearchHits};
use else_wire::items::{Item, ItemKind};
use futures_util::future::join_all;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::api::Client;
use crate::ids::parse_id;
use crate::scopes::{Lease, Registry, Scopes};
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
pub(crate) async fn item_of(
    client: Arc<Client>,
    bot: Uuid,
    hit: &SearchHit,
) -> Result<Item, String> {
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

/// Find in the open conversation, as the desktop's floating field does
/// it: the server counts every match, and Enter walks from the newest
/// toward older ones, one occurrence at a time.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Finding {
    /// Nothing to look for.
    #[default]
    Empty,
    /// Waiting for the server.
    Searching,
    /// `total` matches in `hits`' messages, newest first; `current` is the
    /// one shown, counted from the newest. `query` is what was searched.
    Found {
        query: String,
        hits: Vec<SearchHit>,
        total: usize,
        current: usize,
    },
    Failed,
}

/// The message holding match `index`, counted from the newest, and which of
/// its matches that is, counted from its end.
pub fn locate(hits: &[SearchHit], index: usize) -> Option<(SearchHit, usize)> {
    let mut left = index;
    for hit in hits {
        if left < hit.count {
            return Some((*hit, left));
        }
        left -= hit.count;
    }
    None
}

/// The match after `current` toward older messages, or toward newer ones,
/// wrapping at either end.
pub fn step(current: usize, total: usize, older: bool) -> usize {
    match (older, current) {
        (true, _) => (current + 1) % total,
        (false, 0) => total - 1,
        (false, _) => current - 1,
    }
}

impl Finding {
    /// What the server found for a search.
    fn of(query: String, hits: SearchHits) -> Self {
        Self::Found {
            query,
            total: hits.total,
            hits: hits.hits,
            current: 0,
        }
    }

    /// Moves to the next match toward older messages, or newer ones;
    /// whether there was one to move to.
    pub fn step(&mut self, older: bool) -> bool {
        match self {
            Self::Found { total, current, .. } if *total > 0 => {
                *current = step(*current, *total, older);
                true
            }
            _ => false,
        }
    }

    /// The message of the match shown, and which of its matches it is,
    /// counted from its end.
    pub fn target(&self) -> Option<(SearchHit, usize)> {
        match self {
            Self::Found { hits, current, .. } => locate(hits, *current),
            _ => None,
        }
    }

    /// What was searched, while something matched.
    fn query(&self) -> Option<&str> {
        match self {
            Self::Found {
                query, total: 1.., ..
            } => Some(query),
            _ => None,
        }
    }

    /// What the field says beside it: "2 of 5", "No matches", "…".
    pub fn label(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Searching => "…".into(),
            Self::Found { total: 0, .. } => "No matches".into(),
            Self::Found { total, current, .. } => format!("{} of {total}", current + 1),
            Self::Failed => "Search failed".into(),
        }
    }
}

/// The match shown in the transcript.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct FindTarget {
    /// Its message's id.
    pub item: String,
    /// Where that message is in the chat.
    pub seq: f64,
    /// Which of that message's matches it is, counted from its end, as the
    /// server counts them newest first.
    pub from_end: f64,
    /// Changes with each step, so stepping back to the same message
    /// shows it again.
    pub step: u32,
}

/// The desktop's find field as it shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct FindView {
    /// Beside the field: "2 of 5", "No matches", "…" or "Search failed".
    pub label: String,
    /// The arrows can move: something matched.
    pub can_step: bool,
    /// The match to show.
    pub target: Option<FindTarget>,
    /// What was searched, while something matched: the transcript marks
    /// its matches (`Search.matches`).
    pub query: Option<String>,
}

/// A range of a message's plain text, in UTF-16 code units as JS strings
/// index it.
#[derive(Debug, Clone, Copy, Default, PartialEq, JsObject)]
pub struct TextRange {
    pub start: f64,
    pub end: f64,
}

/// Where `query` shows in `text`, matched as the server matches a search
/// (case, accents and width folded), in UTF-16 code units.
pub fn matches(query: &str, text: &str) -> Vec<TextRange> {
    let Some(needle) = else_plain_text::find::Needle::new(query) else {
        return Vec::new();
    };
    let utf16 = |byte: usize| text[..byte].encode_utf16().count() as f64;
    needle
        .find(text)
        .into_iter()
        .map(|range| TextRange {
            start: utf16(range.start),
            end: utf16(range.end),
        })
        .collect()
}

impl FindView {
    fn of(finding: &Finding, steps: u32) -> Self {
        Self {
            label: finding.label(),
            can_step: matches!(finding, Finding::Found { total: 1.., .. }),
            target: finding.target().map(|(hit, from_end)| FindTarget {
                item: hit.item_id.to_string(),
                seq: hit.seq as f64,
                from_end: from_end as f64,
                step: steps,
            }),
            query: finding.query().map(str::to_owned),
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
    results: Signal<Results>,
    /// Each search supersedes the one before: only the newest lands.
    round: Signal<u64>,
    /// The desktop's find field, with its own rounds.
    finding: Signal<Finding>,
    find_round: Signal<u64>,
    /// How many times the find field moved.
    steps: Signal<u32>,
}

thread_local! {
    static PAGES: Scopes<Uuid, Page> = Scopes::new("This search is closed.");
}

/// Closes every search, as a switch of servers does: what they found
/// belongs to the old server.
pub(crate) fn close_all() {
    PAGES.close_all();
}

/// Searching a bot's chat. Open a search when its page shows and close its
/// lease when the page goes.
#[module]
pub struct Search;

#[module]
impl Search {
    /// Opens a search of `bot`'s chat, or shares it when it is open; the
    /// page's lease, to read and close it by.
    pub fn open(bot: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        PAGES.open(parse_id(&bot, "bot")?, || {
            Ok(Page {
                results: signal(Results::Idle),
                round: signal(0),
                finding: signal(Finding::Empty),
                find_round: signal(0),
                steps: signal(0),
            })
        })
    }

    /// Closes the page's `lease`; the last ends the search. A lease closed
    /// already, or from before a switch of servers, closes nothing.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        PAGES.release(lease);
    }

    /// What the search `lease` holds shows, live; its memo ends with the
    /// page's lease.
    pub fn view(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<SearchView>, String> {
        let page = PAGES.leased(lease)?;
        let results = page.results;
        Ok(page
            .page()
            .run(move || computed(move || results.with(SearchView::of))))
    }

    /// Searches the chat for `query`; empty clears the matches. A newer
    /// search supersedes this one.
    pub fn find(bot: String, query: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let page = PAGES.get(&bot)?;
        let wanted = query.trim().to_owned();
        let (results, round) = (page.results, page.round);
        // A new search, even an empty one, makes any earlier one stale.
        let this = round.get_untracked() + 1;
        round.set(this);
        if wanted.is_empty() {
            results.set(Results::Idle);
            return Ok(());
        }
        let server = session::current()?;
        results.set(Results::Searching);
        page.owner().run(|| {
            spawn(async move {
                let outcome = match find(server.client.clone(), bot, wanted).await {
                    Results::Failed(message) => Results::Failed(session::redact_keys(message)),
                    Results::Found { total, found } => Results::Found {
                        total,
                        found: found
                            .into_iter()
                            .map(|f| Found {
                                item: f.item.map_err(session::redact_keys),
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

    /// The desktop's find field of the search `lease` holds, live.
    pub fn finding(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<FindView>, String> {
        let page = PAGES.leased(lease)?;
        let (finding, steps) = (page.finding, page.steps);
        Ok(page
            .page()
            .run(move || computed(move || finding.with(|f| FindView::of(f, steps.get())))))
    }

    /// Finds `query` in the chat and shows its newest match; empty clears
    /// it. A newer search supersedes this one.
    pub fn locate(bot: String, query: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let page = PAGES.get(&bot)?;
        let wanted = query.trim().to_owned();
        let (finding, round, steps) = (page.finding, page.find_round, page.steps);
        let this = round.get_untracked() + 1;
        round.set(this);
        if wanted.is_empty() {
            finding.set(Finding::Empty);
            return Ok(());
        }
        let server = session::current()?;
        finding.set(Finding::Searching);
        page.owner().run(|| {
            spawn(async move {
                let found = match server.client.clone().search(bot, wanted.clone()).await {
                    Ok(hits) => Finding::of(wanted, hits),
                    Err(_) => Finding::Failed,
                };
                if round.try_get() == Some(this) {
                    batch(|| {
                        finding.try_set(found);
                        if let Some(n) = steps.try_get() {
                            steps.try_set(n + 1);
                        }
                    });
                }
            })
        });
        Ok(())
    }

    /// Where `query` shows in a message's plain text
    /// (`TextView.plainText`), as the server counts it.
    pub fn matches(query: String, text: String) -> Vec<TextRange> {
        matches(&query, &text)
    }

    /// Shows the next match toward older messages, or toward newer ones,
    /// wrapping at either end; nothing to step through changes nothing.
    pub fn step(bot: String, older: bool, _cx: &mut ModuleCx) -> Result<(), String> {
        let page = PAGES.get(&parse_id(&bot, "bot")?)?;
        let mut moved = false;
        page.finding.update(|f| moved = f.step(older));
        if moved {
            page.steps.update(|n| *n += 1);
        }
        Ok(())
    }

    /// The match `item` at `seq` of `bot`'s chat among its neighbours;
    /// rejects with why they could not be shown.
    pub async fn context(bot: String, item: String, seq: f64) -> Result<MatchView, String> {
        let bot = parse_id(&bot, "bot")?;
        let item = Uuid::parse_str(&item).map_err(|_| format!("{item} is not a message id."))?;
        let hit = SearchHit {
            item_id: item,
            seq: seq as i64,
            count: 0,
        };
        let server = session::current()?;
        let items = around(server.client.clone(), bot, hit)
            .await
            .map_err(session::redact_keys)?;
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
    fn a_switch_of_servers_closes_every_search() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let page = || {
            Ok(Page {
                results: signal(Results::Searching),
                round: signal(0),
                finding: signal(Finding::Empty),
                find_round: signal(0),
                steps: signal(0),
            })
        };
        let stale = PAGES.open(Uuid::nil(), page).unwrap();
        crate::session::end_server();
        assert_eq!(
            PAGES.leased(stale).err().as_deref(),
            Some("This search is closed.")
        );
        let fresh = PAGES.open(Uuid::nil(), page).unwrap();
        PAGES.release(stale);
        assert!(PAGES.leased(fresh).is_ok(), "the late close took nothing");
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

    fn hit_of(id: u128, count: usize) -> SearchHit {
        SearchHit {
            item_id: Uuid::from_u128(id),
            seq: id as i64,
            count,
        }
    }

    #[test]
    fn matches_count_from_the_newest_message_and_from_its_end() {
        let hits = [hit_of(9, 2), hit_of(5, 1), hit_of(2, 3)];
        let at = |index| locate(&hits, index).map(|(hit, from_end)| (hit.seq, from_end));
        assert_eq!(at(0), Some((9, 0)));
        assert_eq!(at(1), Some((9, 1)));
        assert_eq!(at(2), Some((5, 0)));
        assert_eq!(at(5), Some((2, 2)));
        assert_eq!(at(6), None);
    }

    #[test]
    fn enter_walks_to_older_matches_and_wraps_and_shift_enter_back() {
        let mut found = Finding::of(
            "x".into(),
            SearchHits {
                total: 3,
                hits: vec![hit_of(9, 2), hit_of(5, 1)],
            },
        );
        assert_eq!(found.label(), "1 of 3");
        assert_eq!(found.target().map(|(h, _)| h.seq), Some(9));
        assert!(found.step(true));
        assert_eq!(
            (found.label().as_str(), found.target().map(|(h, _)| h.seq)),
            ("2 of 3", Some(9))
        );
        assert!(found.step(true));
        assert_eq!(
            (found.label().as_str(), found.target().map(|(h, _)| h.seq)),
            ("3 of 3", Some(5))
        );
        assert!(found.step(true));
        assert_eq!(
            found.label(),
            "1 of 3",
            "past the oldest it wraps to the newest"
        );
        assert!(found.step(false));
        assert_eq!(
            found.label(),
            "3 of 3",
            "before the newest it wraps to the oldest"
        );
    }

    #[test]
    fn a_match_is_marked_as_the_server_counts_it_in_js_string_offsets() {
        let range = |start: f64, end: f64| TextRange { start, end };
        // The emoji is two UTF-16 units: the second match starts at 8, not 9.
        assert_eq!(
            matches("cafe", "Café 🗺 CAFÉ"),
            [range(0.0, 4.0), range(8.0, 12.0)]
        );
        assert_eq!(matches("  ", "anything"), []);
    }

    #[test]
    fn the_field_names_the_match_within_its_message_and_what_was_searched() {
        let mut found = Finding::of(
            "plan".into(),
            SearchHits {
                total: 3,
                hits: vec![hit_of(9, 2), hit_of(5, 1)],
            },
        );
        let view = FindView::of(&found, 0);
        assert_eq!(view.query.as_deref(), Some("plan"));
        assert_eq!(view.target.map(|t| t.from_end), Some(0.0));
        found.step(true);
        assert_eq!(
            FindView::of(&found, 1).target.map(|t| t.from_end),
            Some(1.0)
        );
    }

    #[test]
    fn nothing_to_step_through_stays_put() {
        let mut none = Finding::of(
            "x".into(),
            SearchHits {
                total: 0,
                hits: vec![],
            },
        );
        assert!(!none.step(true));
        assert_eq!(none.label(), "No matches");
        assert_eq!(none.target(), None);
        for mut other in [Finding::Empty, Finding::Searching, Finding::Failed] {
            let before = other.clone();
            assert!(!other.step(false));
            assert_eq!(other, before);
        }
        assert_eq!(Finding::Searching.label(), "…");
        assert_eq!(Finding::Failed.label(), "Search failed");
        assert!(!FindView::of(&none, 0).can_step);
    }

    use serde_json::json;

    use crate::testing::{self, Server};

    const BOT: &str = "00000000-0000-0000-0000-000000000b07";

    /// A server whose searches the test answers.
    fn server() -> Server {
        Server::start(
            |r| {
                r.path
                    .starts_with(&format!("/v1/bots/{BOT}/conversation/search?"))
            },
            |_| (503, testing::error("unavailable", "not here")),
        )
    }

    fn hits(total: usize, seq: i64) -> serde_json::Value {
        json!({"total": total, "hits": [{"item_id": Uuid::from_u128(seq as u128), "seq": seq, "count": total}]})
    }

    /// The find field as it shows: its label and the match's place.
    fn shown(view: Memo<FindView>) -> (String, Option<(f64, u32)>) {
        let view = view.get_untracked();
        (view.label, view.target.map(|t| (t.seq, t.step)))
    }

    #[test]
    fn the_find_field_searches_finds_fails_and_clears() {
        testing::run(async {
            let mut server = server();
            testing::connect(&server);
            let cx = &mut ModuleCx::default();
            let lease = Search::open(BOT.into(), cx).unwrap();
            let view = Search::finding(lease, cx).unwrap();
            assert_eq!(shown(view), (String::new(), None), "empty");

            Search::locate(BOT.into(), " hello ".into(), cx).unwrap();
            assert_eq!(shown(view), ("…".to_owned(), None), "searching");
            let (asked, reply) = server.next().await;
            assert_eq!(
                asked.path,
                format!("/v1/bots/{BOT}/conversation/search?q=hello")
            );
            reply.send((200, hits(3, 9))).unwrap();
            testing::until("the matches land", || shown(view).0 != "…").await;
            assert_eq!(shown(view), ("1 of 3".to_owned(), Some((9.0, 1))));

            Search::locate(BOT.into(), "gone".into(), cx).unwrap();
            let (_, reply) = server.next().await;
            reply
                .send((500, testing::error("internal", "boom")))
                .unwrap();
            testing::until("the failure lands", || shown(view).0 != "…").await;
            assert_eq!(shown(view), ("Search failed".to_owned(), None));

            Search::locate(BOT.into(), "  ".into(), cx).unwrap();
            assert_eq!(shown(view), (String::new(), None), "cleared");
            Search::close(lease, cx);
        });
    }

    #[test]
    fn a_superseded_search_never_lands() {
        testing::run(async {
            let mut server = server();
            testing::connect(&server);
            let cx = &mut ModuleCx::default();
            let lease = Search::open(BOT.into(), cx).unwrap();
            let view = Search::finding(lease, cx).unwrap();
            Search::locate(BOT.into(), "old".into(), cx).unwrap();
            let (_, old) = server.next().await;
            Search::locate(BOT.into(), "new".into(), cx).unwrap();
            let (_, new) = server.next().await;
            // The stale answer comes first: the field still waits.
            old.send((200, hits(5, 4))).unwrap();
            timer(std::time::Duration::from_millis(200)).await;
            assert_eq!(shown(view), ("…".to_owned(), None));
            new.send((200, hits(1, 7))).unwrap();
            testing::until("the newest lands", || shown(view).0 != "…").await;
            assert_eq!(shown(view), ("1 of 1".to_owned(), Some((7.0, 1))));

            // Rejected: clearing supersedes a search still on its way.
            Search::locate(BOT.into(), "late".into(), cx).unwrap();
            let (_, late) = server.next().await;
            Search::locate(BOT.into(), "".into(), cx).unwrap();
            late.send((200, hits(2, 3))).unwrap();
            timer(std::time::Duration::from_millis(200)).await;
            assert_eq!(shown(view), (String::new(), None));
            Search::close(lease, cx);
        });
    }
}

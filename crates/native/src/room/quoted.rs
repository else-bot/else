//! Going from a reply to the message it quotes: the newest earlier message
//! of the same author that the quote is all of, else one it is part of
//! (a passage the owner selected, matched without Markdown, spacing or
//! punctuation). The loaded messages are looked through first, then the
//! server's search for the quote's longest line. The GPUI app's rule.

use else_client::reply::Replying;
use else_wire::items::{Item, ItemKind};
use futures_util::future::join_all;
use uuid::Uuid;

use super::Room;
use crate::session;

/// Where the quoted message is: its id and position.
pub(crate) type Spot = (Uuid, i64);

/// Server matches fetched to compare with the quote.
const CHECKED: usize = 12;

fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The text a Markdown message shows, without link destinations or markup.
fn rendered(text: &str) -> String {
    fn visit(node: &markdown::mdast::Node, out: &mut String) {
        use markdown::mdast::Node;
        match node {
            Node::Text(t) => out.push_str(&t.value),
            Node::InlineCode(c) => out.push_str(&c.value),
            Node::Code(c) => out.push_str(&c.value),
            _ => {}
        }
        for child in node.children().into_iter().flatten() {
            visit(child, out);
        }
        out.push(' ');
    }
    let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) else {
        return text.to_owned();
    };
    let mut out = String::new();
    visit(&root, &mut out);
    out
}

fn quotes_whole(text: &str, original: &str) -> bool {
    text.trim_end().lines().eq(original.lines())
}

fn quotes_part(text: &str, original: &str) -> bool {
    let needle = letters(original);
    !needle.is_empty() && letters(&rendered(text)).contains(&needle)
}

fn by(item: &Item, owner: bool) -> bool {
    item.kind
        == if owner {
            ItemKind::User
        } else {
            ItemKind::Assistant
        }
}

/// The message among `items` (any order) that `original` quotes, written
/// by the owner or the bot, before `before`.
fn pick(items: &[&Item], before: i64, owner: bool, original: &str) -> Option<Spot> {
    let newest = |quotes: fn(&str, &str) -> bool| {
        items
            .iter()
            .filter(|item| item.seq < before && by(item, owner) && quotes(&item.text, original))
            .max_by_key(|item| item.seq)
            .map(|item| (item.id, item.seq))
    };
    newest(quotes_whole).or_else(|| newest(quotes_part))
}

/// What the server is asked for: the quote's longest line.
fn wanted(original: &str) -> Option<String> {
    let line = original
        .lines()
        .map(str::trim)
        .max_by_key(|line| line.len())?;
    (!line.is_empty()).then(|| line.chars().take(200).collect())
}

impl Room {
    /// The message the owner's reply `reply` quotes: its passage numbered
    /// `passage` (from 1) when it cites several.
    pub(crate) async fn find_quoted(
        &self,
        reply: Uuid,
        passage: Option<usize>,
    ) -> Result<Spot, String> {
        let gone = || "The original message is no longer in this conversation.".to_owned();
        let (before, owner, original, found) = self
            .chat
            .with_untracked(|c| {
                let conversation = c.conversation()?;
                let item = conversation.item(reply)?;
                let (owner, original) = match passage {
                    Some(number) => {
                        let (passages, _) = super::quotes::sent_passages(&item.text)?;
                        let cited = passages.into_iter().nth(number.checked_sub(1)?)?;
                        (cited.author == super::quotes::Author::Owner, cited.original)
                    }
                    None => {
                        let replying = Replying::parse(&item.text)?;
                        (replying.owner, replying.original())
                    }
                };
                let found = pick(
                    &conversation.items().collect::<Vec<_>>(),
                    item.seq,
                    owner,
                    &original,
                );
                Some((item.seq, owner, original, found))
            })
            .ok_or("This message quotes no other.")?;
        if let Some(found) = found {
            return Ok(found);
        }
        let wanted = wanted(&original).ok_or_else(gone)?;
        let client = session::current()?.client.clone();
        let hits = client
            .clone()
            .search(self.bot, wanted)
            .await
            .map_err(|err| session::redact_keys(err.to_string()))?;
        let earlier: Vec<_> = hits
            .hits
            .iter()
            .filter(|hit| hit.seq < before)
            .take(CHECKED)
            .collect();
        let items: Vec<Item> = join_all(
            earlier
                .iter()
                .map(|hit| crate::screens::search::item_of(client.clone(), self.bot, hit)),
        )
        .await
        .into_iter()
        .flatten()
        .collect();
        pick(&items.iter().collect::<Vec<_>>(), before, owner, &original).ok_or_else(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(seq: i64, kind: &str, text: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::from_u128(seq as u128), "seq": seq, "turn_id": Uuid::nil(),
            "kind": kind, "text": text, "provider_id": null,
        }))
        .unwrap()
    }

    #[test]
    fn a_quote_goes_to_the_newest_earlier_message_it_is_all_of_else_part_of() {
        let items = [
            item(
                1,
                "assistant",
                "The **report** is ready, see [it](https://x.example).",
            ),
            item(2, "assistant", "Lunch at noon?"),
            item(3, "user", "Lunch at noon?"),
            item(4, "assistant", "Lunch at noon?\nOr one?"),
            item(6, "assistant", "Lunch at noon?"),
        ];
        let items: Vec<&Item> = items.iter().collect();
        let at = |seq: i64| (Uuid::from_u128(seq as u128), seq);
        // The whole message beats a newer one it is only part of.
        assert_eq!(pick(&items, 5, false, "Lunch at noon?"), Some(at(2)));
        assert_eq!(pick(&items, 5, true, "Lunch at noon?"), Some(at(3)));
        // A selected passage, without its Markdown or punctuation.
        assert_eq!(
            pick(&items, 5, false, "report is ready see it"),
            Some(at(1))
        );
        assert_eq!(pick(&items, 5, false, "Dinner"), None);
        assert_eq!(pick(&items, 2, false, "Lunch at noon?"), None);
    }

    #[test]
    fn the_server_is_asked_for_the_quotes_longest_line() {
        assert_eq!(
            wanted("a\n  the longest one \nmid").as_deref(),
            Some("the longest one")
        );
        assert_eq!(wanted("  \n"), None);
    }
}

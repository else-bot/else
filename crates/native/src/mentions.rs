//! Bot mentions in the chat's text, found as the desktop finds them
//! (else_client::mention) and shown in bold: an owner's plain message as
//! text with bold pieces, exactly as typed; a bot's Markdown reply keeps
//! its code untouched.

use else_client::mention::{MentionQuery, Registry, find, find_in_markdown};
use else_wire::bots::Bot;
use nsh_core::prelude::*;
use uuid::Uuid;

use crate::session;

/// An owner's plain message cut at its mentions: each piece with whether
/// it is a mention, to show in bold. Nothing else in the text changes.
pub fn plain(text: &str, bots: &Registry) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut at = 0;
    for mention in find(text, bots) {
        if at < mention.range.start {
            out.push((text[at..mention.range.start].to_owned(), false));
        }
        out.push((text[mention.range.clone()].to_owned(), true));
        at = mention.range.end;
    }
    if at < text.len() {
        out.push((text[at..].to_owned(), false));
    }
    out
}

/// A bot's Markdown reply with its mentions in bold; code, links and HTML
/// left as they are.
pub fn markdown(source: &str, bots: &Registry) -> String {
    let mut out = String::new();
    let mut at = 0;
    for mention in find_in_markdown(source, bots) {
        out.push_str(&source[at..mention.range.start]);
        out.push_str("**");
        out.push_str(&mention.text);
        out.push_str("**");
        at = mention.range.end;
    }
    out.push_str(&source[at..]);
    out
}

/// Byte offset of UTF-16 offset `units` in `text`; none past its end or
/// inside a character (half of a surrogate pair).
pub fn byte_at(text: &str, units: u32) -> Option<usize> {
    let units = units as usize;
    let mut seen = 0;
    for (at, c) in text.char_indices() {
        if seen == units {
            return Some(at);
        }
        if seen > units {
            return None;
        }
        seen += c.len_utf16();
    }
    (seen == units).then_some(text.len())
}

pub fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

/// The mention being typed in `text` at `selection` (UTF-16 units): none
/// for a selection that is not a caret, or one the text does not have.
pub fn query_at(text: &str, selection: (u32, u32)) -> Option<MentionQuery> {
    let start = byte_at(text, selection.0)?;
    let end = byte_at(text, selection.1)?;
    MentionQuery::at(text, start..end)
}

/// The bots offered for `query`, at most five.
pub fn offered_bots(query: &MentionQuery, list: &[Bot]) -> Vec<Bot> {
    query
        .candidates(list)
        .into_iter()
        .filter_map(|id| list.iter().find(|bot| bot.id == id).cloned())
        .take(5)
        .collect()
}

/// The UTF-16 range a pick of `bot` replaces in `text` at `selection`:
/// the mention being typed now, if it still offers that bot. The picker
/// can lag an edit, so a tap goes by what the field holds when it lands.
pub fn pick_range(
    text: &str,
    selection: (u32, u32),
    bot: Uuid,
    list: &[Bot],
) -> Option<(u32, u32)> {
    let query = query_at(text, selection)?;
    query.candidates(list).contains(&bot).then(|| {
        (
            utf16_len(&text[..query.range.start]),
            utf16_len(&text[..query.range.end]),
        )
    })
}

/// A bot a mention being typed can name.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct MentionOffer {
    /// The bot.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its avatar's shape.
    pub avatar_shape: String,
    /// Its avatar's color.
    pub avatar_color: String,
}

/// The bots offered for the mention typed at the caret of `text`, at most
/// five; none for a selection that is not a caret.
pub fn mention_offers(text: &str, start: u32, end: u32) -> Vec<MentionOffer> {
    let Some(query) = query_at(text, (start, end)) else {
        return Vec::new();
    };
    session::bots().with_untracked(|b| {
        offered_bots(&query, &b.list)
            .into_iter()
            .map(|bot: Bot| MentionOffer {
                id: bot.id.to_string(),
                name: bot.name.clone(),
                avatar_shape: crate::tsx::wire_name(&bot.avatar.shape),
                avatar_color: crate::tsx::wire_name(&bot.avatar.color),
            })
            .collect()
    })
}

/// `text` with the mention typed at the caret replaced by `bot`'s name and
/// a space, and the caret after it (UTF-16 units); none when the field moved
/// on and no longer offers that bot.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Picked {
    /// The new text.
    pub text: String,
    /// Where the caret goes.
    pub caret: u32,
}

/// Writes `bot`'s name in place of the mention typed at the caret.
pub fn pick_mention(text: &str, start: u32, end: u32, bot: Uuid) -> Option<Picked> {
    let name = session::bots().with_untracked(|b| {
        let range = pick_range(text, (start, end), bot, &b.list)?;
        let name = b.list.iter().find(|it| it.id == bot)?.name.clone();
        Some((range, name))
    });
    let ((from, to), name) = name?;
    let inserted = format!("@{name} ");
    let mut out = text.to_owned();
    let (a, b) = (byte_at(text, from)?, byte_at(text, to)?);
    out.replace_range(a..b, &inserted);
    Some(Picked {
        text: out,
        caret: from + utf16_len(&inserted),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::bots::Bot;
    use uuid::Uuid;

    fn bots(names: &[&str]) -> Registry {
        let list: Vec<Bot> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                serde_json::from_value(serde_json::json!({
                    "id": Uuid::from_u128(i as u128 + 1), "name": name,
                }))
                .unwrap()
            })
            .collect();
        Registry::new(&list)
    }

    #[test]
    fn an_owner_message_bolds_mentions_and_keeps_the_rest_as_typed() {
        assert_eq!(
            plain("Ask @Scout *now*\n  https://a.b?x&amp;y", &bots(&["Scout"])),
            [
                ("Ask ".to_owned(), false),
                ("@Scout".to_owned(), true),
                (" *now*\n  https://a.b?x&amp;y".to_owned(), false),
            ]
        );
    }

    #[test]
    fn a_reply_bolds_mentions_in_prose_only() {
        assert_eq!(
            markdown(
                "Ask @Scout, run ``@Scout`` or [him](@Scout)\n~~~\n@Scout\n~~~",
                &bots(&["Scout"])
            ),
            "Ask **@Scout**, run ``@Scout`` or [him](@Scout)\n~~~\n@Scout\n~~~"
        );
    }
}

#[cfg(test)]
mod picking {
    use super::*;

    fn bots(names: &[&str]) -> Vec<Bot> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                serde_json::from_value(serde_json::json!({
                    "id": Uuid::from_u128(i as u128 + 1), "name": name,
                }))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn a_utf16_offset_maps_to_a_byte_only_on_a_character() {
        let text = "Hé 😀 @Sc";
        assert_eq!(byte_at(text, 0), Some(0));
        assert_eq!(byte_at(text, 2), Some("Hé".len()));
        // The emoji is two UTF-16 units and four bytes.
        assert_eq!(byte_at(text, 4), None, "inside the emoji");
        assert_eq!(byte_at(text, 5), Some("Hé 😀".len()));
        assert_eq!(byte_at(text, 9), Some(text.len()));
        assert_eq!(byte_at(text, 10), None, "past the end");
    }

    #[test]
    fn a_pick_replaces_the_mention_typed_now_and_only_one_still_offered() {
        let list = bots(&["Scout", "Ledger"]);
        let scout = Uuid::from_u128(1);
        // The field changed since the picker showed: the range follows it.
        assert_eq!(pick_range("😀 @Sc", (6, 6), scout, &list), Some((3, 6)));
        assert_eq!(
            pick_range("@Scz", (4, 4), scout, &list),
            None,
            "no longer offered"
        );
        assert_eq!(
            pick_range("@Sc", (1, 3), scout, &list),
            None,
            "a selection, not a caret"
        );
        assert_eq!(
            pick_range("@Sc", (9, 9), scout, &list),
            None,
            "a caret the text lacks"
        );
    }
}

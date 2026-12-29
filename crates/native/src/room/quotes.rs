//! What the next message quotes, as the GPUI app has it: at most one whole
//! message picked with Reply, which the composer's words answer, and the
//! passages the owner selected and cited, each with its own comment. One
//! quote is sent as a plain reply; several as "Replying to N passages:".

use uuid::Uuid;

use super::Room;
use crate::conversation::Row;
use crate::screens::search::TextRange;

/// Who wrote a quoted message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Author {
    Owner,
    Bot,
}

impl Author {
    /// How a reply names the message, as the desktop does.
    pub(super) fn subject(self) -> &'static str {
        match self {
            Self::Owner => "my earlier message",
            Self::Bot => "your earlier message",
        }
    }

    /// What the composer says above the quote.
    pub(super) fn replying(self) -> &'static str {
        match self {
            Self::Owner => "Replying to yourself",
            Self::Bot => "Replying to the bot",
        }
    }
}

/// How a quote entered the next message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum QuoteKind {
    /// A whole message picked with Reply: one at most, answered by the
    /// composer's own words.
    Reply,
    /// Text the owner selected and cited, with its own comment.
    Passage,
}

/// A message, or a passage of one, the next message answers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Quote {
    pub(super) id: Uuid,
    pub(super) kind: QuoteKind,
    /// The message it comes from.
    pub(super) item: Uuid,
    pub(super) author: Author,
    pub(super) text: String,
    /// What the owner says of a passage.
    pub(super) comment: String,
}

/// `text` on one line.
pub(super) fn flatten(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The quote of message `item` when `row` is it: all of its text, or the
/// `passage` of it the owner selected (none selected quotes it all).
pub(super) fn quote_of(row: Row, item: Uuid, passage: Option<&str>) -> Option<Quote> {
    let (author, text) = match row {
        Row::Owner { id, text, .. } if id == item => (Author::Owner, text),
        Row::Bot { id, text, .. } if id == item => (Author::Bot, text),
        _ => return None,
    };
    let (kind, text) = match passage.map(str::trim) {
        Some(passage) if !passage.is_empty() => (QuoteKind::Passage, passage.to_owned()),
        _ => (QuoteKind::Reply, text),
    };
    Some(Quote {
        id: Uuid::new_v4(),
        kind,
        item,
        author,
        text,
        comment: String::new(),
    })
}

/// The text sent for `typed` with `quotes`, as the GPUI app writes it; none
/// when there is nothing to say: a quote needs a comment or the owner's
/// own words.
pub(super) fn written(quotes: &[Quote], typed: &str) -> Option<String> {
    let note = typed.trim();
    match quotes {
        [] => (!note.is_empty()).then(|| note.to_owned()),
        [quote] => {
            let comment = quote.comment.trim();
            let body = match (comment.is_empty(), note.is_empty()) {
                (true, true) => return None,
                (true, false) => note.to_owned(),
                (false, true) => comment.to_owned(),
                (false, false) => format!("{comment}\n\n{note}"),
            };
            Some(else_client::reply::replying_to(
                quote.author.subject(),
                &quote.text,
                &body,
            ))
        }
        quotes => {
            if note.is_empty() && quotes.iter().all(|q| q.comment.trim().is_empty()) {
                return None;
            }
            let mut message = format!("Replying to {} passages:", quotes.len());
            for (ix, quote) in quotes.iter().enumerate() {
                message.push_str(&format!(
                    "\n\n[{}] From {}:\n{}",
                    ix + 1,
                    quote.author.subject(),
                    else_client::reply::quote(&quote.text)
                ));
                let comment = quote.comment.trim();
                if !comment.is_empty() {
                    message.push_str("\n\n");
                    message.push_str(comment);
                }
            }
            if !note.is_empty() {
                message.push_str("\n\n---\n\n");
                message.push_str(note);
            }
            Some(message)
        }
    }
}

/// One passage of a sent "Replying to N passages:" message.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SentPassage {
    pub(super) author: Author,
    /// The quoted text, as the conversation stored it.
    pub(super) original: String,
    /// What the owner said of it.
    pub(super) comment: String,
}

/// A sent multi-passage reply read back: its passages and the owner's
/// closing words; none for any other message.
pub(super) fn sent_passages(message: &str) -> Option<(Vec<SentPassage>, String)> {
    let (first, mut rest) = message.split_once("\n\n")?;
    let count: usize = first
        .strip_prefix("Replying to ")?
        .strip_suffix(" passages:")?
        .parse()
        .ok()
        .filter(|count| (2..=message.len()).contains(count))?;
    let mut passages = Vec::with_capacity(count);
    for number in 1..=count {
        let (author, after) = [Author::Bot, Author::Owner]
            .into_iter()
            .find_map(|author| {
                let header = format!("[{number}] From {}:\n", author.subject());
                rest.strip_prefix(header.as_str())
                    .map(|after| (author, after))
            })?;
        let mut original = Vec::new();
        let mut at = 0;
        for line in after.split_inclusive('\n') {
            let Some(quoted) = line.trim_end_matches('\n').strip_prefix('>') else {
                break;
            };
            original.push(quoted.strip_prefix(' ').unwrap_or(quoted));
            at += line.len();
        }
        if original.is_empty() {
            return None;
        }
        let after = after[at..].trim_start_matches('\n');
        let next = format!("\n\n[{}] From ", number + 1);
        let (comment, tail) = if number < count {
            let end = after
                .strip_prefix(&next[2..])
                .map(|_| 0)
                .or_else(|| after.find(&next))?;
            (&after[..end], after[end..].trim_start_matches('\n'))
        } else {
            match after
                .strip_prefix("---\n\n")
                .map(|note| ("", note))
                .or_else(|| after.split_once("\n\n---\n\n"))
            {
                Some((comment, note)) => (comment, note),
                None => (after, ""),
            }
        };
        passages.push(SentPassage {
            author,
            original: original.join("\n"),
            comment: comment.trim().to_owned(),
        });
        rest = tail;
    }
    Some((passages, rest.trim().to_owned()))
}

fn letters(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Where `passage` shows in `shown`, a message's plain text, ignoring
/// spacing and punctuation, in UTF-16 code units.
pub(super) fn passage_range(shown: &str, passage: &str) -> Option<TextRange> {
    let needle: Vec<char> = letters(passage).chars().collect();
    if needle.is_empty() {
        return None;
    }
    let hay: Vec<(usize, char)> = shown
        .char_indices()
        .filter(|(_, c)| c.is_alphanumeric())
        .flat_map(|(at, c)| c.to_lowercase().map(move |lower| (at, lower)))
        .collect();
    let start = hay
        .windows(needle.len())
        .position(|window| window.iter().map(|(_, c)| *c).eq(needle.iter().copied()))?;
    let (first, _) = hay[start];
    let (last, _) = hay[start + needle.len() - 1];
    let end = last + shown[last..].chars().next().map_or(0, char::len_utf8);
    let utf16 = |byte: usize| shown[..byte].encode_utf16().count() as f64;
    Some(TextRange {
        start: utf16(first),
        end: utf16(end),
    })
}

/// Puts `quote` in `quotes`: a whole-message reply takes the place of the
/// one there, as a message has one at most; a passage there already stays.
pub(super) fn restore(quotes: &mut Vec<Quote>, quote: Quote) {
    let place = quotes.iter_mut().find(|now| {
        now.id == quote.id || (now.kind == QuoteKind::Reply && quote.kind == QuoteKind::Reply)
    });
    match place {
        Some(now) => *now = quote,
        None => quotes.push(quote),
    }
}

impl Room {
    /// Sets the whole message the next one replies to: message `item` of
    /// the chat, in place of any earlier one; cited passages stay. None
    /// drops the reply.
    pub fn reply_to(&self, item: Option<Uuid>) {
        let reply = item.and_then(|item| self.find_row(|row| quote_of(row, item, None)));
        self.quotes.update(|quotes| match reply {
            Some(reply) => restore(quotes, reply),
            None => quotes.retain(|q| q.kind != QuoteKind::Reply),
        });
    }

    /// Cites `passage`, the part of message `item` the owner selected, with
    /// what they say of it.
    pub fn cite(&self, item: Uuid, passage: &str, comment: &str) -> Result<(), String> {
        if passage.trim().is_empty() {
            return Err("Select the text to cite.".into());
        }
        let mut quote = self
            .find_row(|row| quote_of(row, item, Some(passage)))
            .ok_or("That message is no longer in this conversation.")?;
        quote.comment = comment.trim().to_owned();
        self.quotes.update(|quotes| quotes.push(quote));
        Ok(())
    }

    /// Changes what the owner says of the cited passage `id`.
    pub fn comment_quote(&self, id: Uuid, comment: &str) {
        self.quotes.update(|quotes| {
            if let Some(quote) = quotes.iter_mut().find(|q| q.id == id) {
                quote.comment = comment.trim().to_owned();
            }
        });
    }

    /// Takes quote `id` out of the next message.
    pub fn remove_quote(&self, id: Uuid) {
        self.quotes.update(|quotes| quotes.retain(|q| q.id != id));
    }

    /// Takes every quote out of the next message.
    pub fn clear_quotes(&self) {
        self.quotes.set(Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(kind: QuoteKind, author: Author, text: &str, comment: &str) -> Quote {
        Quote {
            id: Uuid::new_v4(),
            kind,
            item: Uuid::nil(),
            author,
            text: text.into(),
            comment: comment.into(),
        }
    }

    #[test]
    fn a_reply_quotes_the_selected_passage_or_the_whole_message() {
        let id = Uuid::from_u128(4);
        let bot = || Row::Bot {
            id,
            text: "First line.\nSecond line.".into(),
            files: vec![],
            streaming: false,
            reaction: None,
        };
        let passage = quote_of(bot(), id, Some("  Second line. ")).unwrap();
        assert_eq!(
            (passage.kind, passage.author, passage.text.as_str()),
            (QuoteKind::Passage, Author::Bot, "Second line.")
        );
        let whole = quote_of(bot(), id, Some(" ")).unwrap();
        assert_eq!(
            (whole.kind, whole.text.as_str()),
            (QuoteKind::Reply, "First line.\nSecond line.")
        );
        assert_eq!(quote_of(bot(), Uuid::from_u128(5), Some("First")), None);
        let note = Row::Note {
            id,
            text: "Stopped".into(),
        };
        assert_eq!(quote_of(note, id, None), None);
    }

    #[test]
    fn one_commented_passage_is_sent_as_a_plain_reply() {
        let one = [quote(
            QuoteKind::Passage,
            Author::Bot,
            "Use staging.",
            "On dev.",
        )];
        assert_eq!(
            written(&one, " ").as_deref(),
            Some("Replying to your earlier message:\n> Use staging.\n\nOn dev.")
        );
        assert_eq!(
            written(&one, "Thanks").as_deref(),
            Some("Replying to your earlier message:\n> Use staging.\n\nOn dev.\n\nThanks")
        );
        let bare = [quote(QuoteKind::Reply, Author::Owner, "Hi", "")];
        assert_eq!(written(&bare, "  "), None, "a reply needs words");
        assert_eq!(written(&[], " Hello "), Some("Hello".to_owned()));
    }

    #[test]
    fn several_passages_number_each_quote_end_with_the_note_and_read_back() {
        let quotes = [
            quote(
                QuoteKind::Passage,
                Author::Bot,
                "Hide internal rows.\nKeep counts.",
                "Only on hover.",
            ),
            quote(QuoteKind::Passage, Author::Owner, "Use tabs.", ""),
        ];
        let message = written(&quotes, "Ship it after.").unwrap();
        assert_eq!(
            message,
            "Replying to 2 passages:\n\n\
             [1] From your earlier message:\n\
             > Hide internal rows.\n\
             > Keep counts.\n\n\
             Only on hover.\n\n\
             [2] From my earlier message:\n\
             > Use tabs.\n\n\
             ---\n\n\
             Ship it after."
        );
        let (passages, note) = sent_passages(&message).unwrap();
        assert_eq!(
            passages,
            [
                SentPassage {
                    author: Author::Bot,
                    original: "Hide internal rows.\nKeep counts.".into(),
                    comment: "Only on hover.".into(),
                },
                SentPassage {
                    author: Author::Owner,
                    original: "Use tabs.".into(),
                    comment: String::new(),
                },
            ]
        );
        assert_eq!(note, "Ship it after.");
        // Without a closing note, the last passage keeps its comment.
        let twice = [quotes[0].clone(), quotes[0].clone()];
        let (passages, note) = sent_passages(&written(&twice, "").unwrap()).unwrap();
        assert_eq!(passages[1].comment, "Only on hover.");
        assert_eq!(note, "");
        assert_eq!(sent_passages("Replying to 2 passages:\n\nplain"), None);
        assert_eq!(sent_passages("Hello"), None);
    }

    #[test]
    fn several_passages_need_a_comment_or_a_note() {
        let bare = [
            quote(QuoteKind::Passage, Author::Bot, "a", ""),
            quote(QuoteKind::Passage, Author::Bot, "b", ""),
        ];
        assert_eq!(written(&bare, " "), None);
        assert!(written(&bare, "why?").is_some());
    }

    #[test]
    fn a_passage_is_found_in_the_shown_text_ignoring_spacing_and_punctuation() {
        let range = |start: f64, end: f64| Some(TextRange { start, end });
        assert_eq!(
            passage_range("The report is ready, see it.", "report is ready see"),
            range(4.0, 24.0)
        );
        // UTF-16 units, as the text view counts them.
        assert_eq!(passage_range("😀 café ok", "café"), range(3.0, 7.0));
        assert_eq!(passage_range("Hello", "  ,"), None);
        assert_eq!(passage_range("Hello", "bye"), None);
    }
}

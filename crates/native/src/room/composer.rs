//! The composer of an open chat: the message being sent and its request,
//! the files picked for it and their uploads, and the message it replies
//! to.

use std::sync::Arc;

use else_client::request::Request;
use else_wire::items::{Attachment, MAX_FILE_BYTES, MAX_FILES};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::Room;
use crate::api::{ClientError, Message};
use crate::conversation::Row;
use crate::session;

/// Who wrote a quoted message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Author {
    Owner,
    Bot,
}

impl Author {
    /// How a reply names the message, as the desktop does.
    fn subject(self) -> &'static str {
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

/// The message the next one replies to: who wrote it and its text.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Quote {
    pub(super) author: Author,
    pub(super) text: String,
}

/// The quote of message `item` when `row` is it: all of its text, or the
/// `passage` of it the owner selected (none selected quotes it all).
fn quote_of(row: Row, item: Uuid, passage: Option<&str>) -> Option<Quote> {
    let (author, text) = match row {
        Row::Owner { id, text, .. } if id == item => (Author::Owner, text),
        Row::Bot { id, text, .. } if id == item => (Author::Bot, text),
        _ => return None,
    };
    let text = match passage.map(str::trim) {
        Some(passage) if !passage.is_empty() => passage.to_owned(),
        _ => text,
    };
    Some(Quote { author, text })
}

/// The composer's message and the request ID it is sent under. A send
/// whose outcome is unknown keeps both: sending the same text and files
/// again repeats it under that ID, so the server cannot post it twice; any
/// change makes a new message.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Outgoing {
    request_id: Uuid,
    message: Message,
}

/// A file the composer holds for the next message: uploaded as soon as it
/// is picked, so Send only names it.
#[derive(Clone)]
pub(super) struct Pending {
    pub(super) file: Attachment,
    pub(super) upload: Upload,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file && self.upload == other.upload
    }
}

#[derive(Clone)]
pub(super) enum Upload {
    Uploading,
    Done,
    /// Not stored, or not known to be: its bytes stay so a retry sends it
    /// under the same ID, which the server takes once.
    Failed {
        message: String,
        data: Arc<Vec<u8>>,
    },
}

/// A file taken out of the next message, and where it was, so Undo puts
/// it back as it was: uploaded, or with its bytes for a retry.
#[derive(Clone, PartialEq)]
pub(super) struct Removed {
    at: usize,
    item: Pending,
}

impl Removed {
    /// The file's name, for "Removed report.pdf · Undo".
    pub(super) fn name(&self) -> &str {
        &self.item.file.name
    }
}

/// Takes file `file` out of `pending`; what Undo needs to put it back.
fn take(pending: &mut Vec<Pending>, file: Uuid) -> Option<Removed> {
    let at = pending.iter().position(|item| item.file.id == file)?;
    Some(Removed {
        at,
        item: pending.remove(at),
    })
}

/// Puts `removed` back where it was, unless it is there already.
fn put_back(pending: &mut Vec<Pending>, removed: Removed) {
    if pending
        .iter()
        .any(|item| item.file.id == removed.item.file.id)
    {
        return;
    }
    let at = removed.at.min(pending.len());
    pending.insert(at, removed.item);
}

impl PartialEq for Upload {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Uploading, Self::Uploading) | (Self::Done, Self::Done) => true,
            (Self::Failed { message: a, .. }, Self::Failed { message: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// Where a message is sent from: the composer, with its files and quote,
/// or a card, with its words alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SentFrom {
    Composer,
    Card,
}

impl Room {
    /// Sends `typed` with the picked files, replying to the quote when there is
    /// one; whether the server took it. The composer's text is the caller's:
    /// clear it only then, so a refused or lost message keeps its words (and a
    /// lost one its request ID, while they stay the same).
    pub async fn send(&self, typed: String) -> Result<bool, String> {
        self.send_from(typed, SentFrom::Composer).await
    }

    /// Sends `typed` alone, without the composer's files or quote: a
    /// question card's own answer, which skips the card as a new message
    /// does. It has its own request, so the composer's unconfirmed message
    /// keeps its request ID. Whether the server took it; why not, for the
    /// card to show, when it did not.
    pub async fn send_answer(&self, typed: String) -> Result<bool, String> {
        if self.send_from(typed, SentFrom::Card).await? {
            return Ok(true);
        }
        let problem = self.answers.with_untracked(|o| {
            session::problem(
                o,
                "Your answer may have been sent. Sending it again unchanged cannot post it twice.",
            )
        });
        problem.map_or(Ok(false), Err)
    }

    /// The message the composer (or a card, with its words alone) sends
    /// for `typed`, and the quote it answers; refused while there is
    /// nothing to send or a file still uploads.
    fn compose(&self, typed: &str, from: SentFrom) -> Result<(Message, Option<Quote>), String> {
        let composer = from == SentFrom::Composer;
        let files: Vec<Attachment> = if composer {
            self.pending
                .with_untracked(|p| p.iter().map(|item| item.file.clone()).collect())
        } else {
            Vec::new()
        };
        let uploaded = !composer
            || self
                .pending
                .with_untracked(|p| p.iter().all(|item| item.upload == Upload::Done));
        if (typed.is_empty() && files.is_empty()) || !uploaded {
            return Err("Nothing to send yet.".into());
        }
        let quoted = if composer {
            self.quote.get_untracked()
        } else {
            None
        };
        // A reply quotes the message it answers, as the desktop writes it.
        let text = match &quoted {
            Some(q) => else_client::reply::replying_to(q.author.subject(), &q.text, typed),
            None => typed.to_owned(),
        };
        let message = Message {
            text,
            files,
            // Only the draft card's Send carries a draft.
            draft: None,
            answers_notice: None,
            reaction: None,
        };
        Ok((message, quoted))
    }

    /// The composer's message has left it: its files and the quote it
    /// answers go with its words.
    fn sent_off(&self, message: &Message, quoted: &Option<Quote>) {
        if self.quote.try_get().is_some_and(|now| now == *quoted) {
            self.quote.try_set(None);
        }
        session::try_update(self.pending, |p| {
            p.retain(|item| !message.files.contains(&item.file))
        });
        // A file taken out before this send stays out.
        self.removed.try_set(None);
    }

    /// The message the server took joins the loaded chat.
    pub(super) fn insert_sent(&self, sent: else_wire::conversation::Sent) {
        session::try_update(self.chat, |c| {
            // A late answer can name a message older than the loaded page;
            // inserting it would open a gap below.
            if let Some(conversation) = c.conversation_mut()
                && conversation
                    .items()
                    .next()
                    .is_none_or(|oldest| sent.item.seq >= oldest.seq)
            {
                conversation.insert_item(sent.item);
                conversation.insert_turn(sent.turn);
            }
        });
    }

    /// Sends `typed` with the picked files, replying to the quote, as the
    /// desktop does: the message leaves the composer at once and shows in
    /// the transcript, "Sending…", until the server confirms it
    /// (`super::sends`). The caller empties its field.
    pub fn post(&self, typed: String) -> Result<(), String> {
        let typed = typed.trim().to_owned();
        let (message, quoted) = self.compose(&typed, SentFrom::Composer)?;
        let unsent = super::sends::Unsent::new(message.clone(), typed, quoted.clone());
        batch(|| {
            super::sends::post(self.bot, unsent)?;
            self.sent_off(&message, &quoted);
            Ok(())
        })
    }

    /// Takes the refused message `request` back into the composer: its
    /// files and quote return, and its words, which the caller puts in
    /// its field.
    pub fn edit_unsent(&self, request: Uuid) -> Option<String> {
        let unsent = super::sends::take_rejected(self.bot, request)?;
        batch(|| {
            if let Some(quote) = unsent.quote.clone() {
                self.quote.set(Some(quote));
            }
            self.pending.update(|p| {
                for file in &unsent.message.files {
                    if !p.iter().any(|item| item.file.id == file.id) {
                        p.push(Pending {
                            file: file.clone(),
                            upload: Upload::Done,
                        });
                    }
                }
            });
        });
        Some(unsent.typed)
    }

    async fn send_from(&self, typed: String, from: SentFrom) -> Result<bool, String> {
        let bot = self.bot;
        let typed = typed.trim().to_owned();
        let composer = from == SentFrom::Composer;
        let (message, quoted) = self.compose(&typed, from)?;
        let outbox = if composer { self.outbox } else { self.answers };
        if !composer && outbox.with_untracked(Request::busy) {
            return Err("Your answer is still sending.".into());
        }
        let op = outbox.with_untracked(|o| match o.unconfirmed_op() {
            Some(unconfirmed) if unconfirmed.message == message => unconfirmed.clone(),
            _ => Outgoing {
                request_id: Uuid::new_v4(),
                message: message.clone(),
            },
        });
        let client = session::current()?.client.clone();
        let room = super::room(bot)?;
        let sent = self.owner.run(|| {
            session::submit_and_wait(
                outbox,
                op,
                move |op| client.send(bot, op.message.request(op.request_id)),
                move |sent| {
                    batch(|| {
                        if !outbox.try_set(Request::Idle) {
                            return;
                        }
                        // The words and the quote they answer leave together.
                        if composer {
                            room.sent_off(&message, &quoted);
                        }
                        room.insert_sent(sent);
                    });
                },
            )
        });
        // Settled when the server took it; dropped when it did not.
        Ok(sent.await.is_some())
    }

    /// Forgets why the last send failed, once the owner edits the message.
    pub fn edited(&self) {
        if matches!(self.outbox.get_untracked(), Request::Failed(_)) {
            self.outbox.set(Request::Idle);
        }
    }

    /// Sets the message the next one replies to: message `item` of the chat.
    pub fn reply_to(&self, item: Option<Uuid>) {
        let quote = item.and_then(|item| self.find_row(|row| quote_of(row, item, None)));
        self.quote.set(quote);
    }

    /// Sets the next message to reply to `passage`, the part of message
    /// `item` the owner selected (Primary+Shift+C).
    pub fn reply_to_passage(&self, item: Uuid, passage: &str) {
        if let Some(quote) = self.find_row(|row| quote_of(row, item, Some(passage))) {
            self.quote.set(Some(quote));
        }
    }

    /// Picks photos (`photos`) or files (`files`) for the next message and
    /// uploads them at once. Problems with what was picked show in the
    /// composer's `attachNotice`.
    pub async fn attach(&self, from: String) -> Result<(), String> {
        use nsh_core::picker::{FilePickRequest, PickRequest, PickedStatus};
        let bot = self.bot;
        let room_left = MAX_FILES.saturating_sub(self.pending.with_untracked(Vec::len)) as u32;
        if room_left == 0 {
            self.attach_notice.set(Some(format!(
                "A message carries at most {MAX_FILES} files."
            )));
            return Ok(());
        }
        self.attach_notice.set(None);
        let picked = match from.as_str() {
            "photos" => {
                let mut request = PickRequest::new(true, room_left);
                request.max_dimension = Some(DevicePixels(2048));
                pick_images(request).await
            }
            "files" => {
                pick_files(FilePickRequest::new(true, room_left).max_size(MAX_FILE_BYTES as u64))
                    .await
            }
            other => return Err(format!("Cannot pick from {other}.")),
        };
        // The chat may have closed while the picker was up, or while iOS read
        // what was picked: nothing more goes to it.
        if !super::is_open(bot, self) {
            return Ok(());
        }
        for picked in picked {
            if picked.status == PickedStatus::TooLarge || picked.len > MAX_FILE_BYTES as u64 {
                self.too_large(&picked.name);
                continue;
            }
            self.add_file(picked.name, picked.mime, picked.data.bytes().to_vec());
        }
        Ok(())
    }

    /// Says `name` is too large to send.
    pub(super) fn too_large(&self, name: &str) {
        self.attach_notice.try_set(Some(format!(
            "{name} is larger than {} MB.",
            MAX_FILE_BYTES / (1024 * 1024)
        )));
    }

    /// Adds a file to the next message and starts its upload; refused with
    /// a notice past the most files a message carries or the largest file.
    pub(super) fn add_file(&self, name: String, media_type: String, data: Vec<u8>) {
        if self.pending.with_untracked(Vec::len) >= MAX_FILES {
            self.attach_notice.try_set(Some(format!(
                "A message carries at most {MAX_FILES} files."
            )));
            return;
        }
        if data.len() > MAX_FILE_BYTES {
            self.too_large(&name);
            return;
        }
        let data = Arc::new(data);
        let file = Attachment {
            id: Uuid::new_v4(),
            name,
            media_type,
            size: data.len() as u64,
        };
        session::try_update(self.pending, |p| {
            p.push(Pending {
                file: file.clone(),
                upload: Upload::Uploading,
            })
        });
        self.upload(file, data);
    }

    /// Uploads one picked file and records how it went.
    fn upload(&self, file: Attachment, data: Arc<Vec<u8>>) {
        let id = file.id;
        let pending = self.pending;
        let marked = session::try_update(pending, |p| {
            if let Some(item) = p.iter_mut().find(|item| item.file.id == id) {
                item.upload = Upload::Uploading;
            }
        });
        if !marked {
            return;
        }
        let Ok(server) = session::current() else {
            return;
        };
        let client = server.client.clone();
        let bot = self.bot;
        self.owner.run(|| {
            spawn(async move {
                let result = client.upload_attachment(bot, file, data.clone()).await;
                session::try_update(pending, |p| {
                    let Some(item) = p.iter_mut().find(|item| item.file.id == id) else {
                        return;
                    };
                    item.upload = match result {
                        Ok(stored) => {
                            item.file = stored;
                            Upload::Done
                        }
                        Err(err) => Upload::Failed {
                            message: session::redact_keys(match err {
                                ClientError::Api { message, .. } => message,
                                err if err.outcome_unknown() => format!("{err} Tap to try again."),
                                err => err.to_string(),
                            }),
                            data,
                        },
                    };
                });
            });
        });
    }

    /// Uploads a picked file that failed again, under the same ID.
    pub fn retry_upload(&self, file: Uuid) {
        let failed = self.pending.with_untracked(|p| {
            p.iter()
                .find(|item| item.file.id == file)
                .and_then(|item| match &item.upload {
                    Upload::Failed { data, .. } => Some((item.file.clone(), data.clone())),
                    _ => None,
                })
        });
        if let Some((file, data)) = failed {
            self.upload(file, data);
        }
    }

    /// Takes a picked file out of the next message; Undo puts it back.
    pub fn remove_file(&self, file: Uuid) {
        let mut removed = None;
        self.pending.update(|p| removed = take(p, file));
        if removed.is_some() {
            self.removed.set(removed);
        }
    }

    /// Puts back the file last taken out of the next message.
    pub fn undo_remove(&self) {
        if let Some(removed) = self.removed.get_untracked() {
            batch(|| {
                self.removed.set(None);
                self.pending.update(|p| put_back(p, removed));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(n: u128, name: &str) -> Pending {
        Pending {
            file: Attachment {
                id: Uuid::from_u128(n),
                name: name.into(),
                media_type: "text/plain".into(),
                size: 1,
            },
            upload: Upload::Done,
        }
    }

    fn names(pending: &[Pending]) -> Vec<&str> {
        pending.iter().map(|p| p.file.name.as_str()).collect()
    }

    #[test]
    fn undo_puts_a_removed_file_back_where_it_was() {
        let mut pending = vec![picked(1, "a.txt"), picked(2, "b.txt"), picked(3, "c.txt")];
        let removed = take(&mut pending, Uuid::from_u128(2)).expect("it was picked");
        assert_eq!(removed.name(), "b.txt");
        assert_eq!(names(&pending), ["a.txt", "c.txt"]);
        put_back(&mut pending, removed.clone());
        assert_eq!(names(&pending), ["a.txt", "b.txt", "c.txt"]);
        // Twice changes nothing; a file not picked is not taken.
        put_back(&mut pending, removed);
        assert_eq!(names(&pending), ["a.txt", "b.txt", "c.txt"]);
        assert!(take(&mut pending, Uuid::from_u128(9)).is_none());
    }

    #[test]
    fn undo_after_the_list_shrank_puts_the_file_last() {
        let mut pending = vec![picked(1, "a.txt"), picked(2, "b.txt")];
        let removed = take(&mut pending, Uuid::from_u128(2)).expect("it was picked");
        take(&mut pending, Uuid::from_u128(1));
        put_back(&mut pending, removed);
        assert_eq!(names(&pending), ["b.txt"]);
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
        assert_eq!(
            quote_of(bot(), id, Some("  Second line. ")),
            Some(Quote {
                author: Author::Bot,
                text: "Second line.".into()
            })
        );
        assert_eq!(
            quote_of(bot(), id, Some(" ")),
            Some(Quote {
                author: Author::Bot,
                text: "First line.\nSecond line.".into()
            })
        );
        assert_eq!(quote_of(bot(), Uuid::from_u128(5), Some("First")), None);
        let note = Row::Note {
            id,
            text: "Stopped".into(),
        };
        assert_eq!(quote_of(note, id, None), None);
    }

    use std::rc::Rc;

    use serde_json::{Value, json};

    use crate::testing::{self, Received, Server};

    const BOT: Uuid = Uuid::from_u128(0xb07);
    const LOST: &str =
        "boom Your answer may have been sent. Sending it again unchanged cannot post it twice.";

    /// A server whose new messages the test answers; its chat is empty.
    fn server() -> Server {
        Server::start(
            |r| r.method == "POST" && r.path == format!("/v1/bots/{BOT}/turns"),
            |r| {
                if r.path == format!("/v1/bots/{BOT}/conversation?limit=50") {
                    (
                        200,
                        json!({
                            "event_cursor": "srv:bot:1", "items": [], "turns": [],
                            "activity": {"phase": "idle", "active_turn_id": null, "queued_count": 0},
                        }),
                    )
                } else {
                    (503, testing::error("unavailable", "not here"))
                }
            },
        )
    }

    /// What the server answers a message it took.
    fn took(asked: &Received) -> (u16, Value) {
        let (turn, request) = (Uuid::new_v4(), &asked.body["request_id"]);
        (
            201,
            json!({
                "item": {
                    "id": Uuid::new_v4(), "seq": 2, "turn_id": turn, "request_id": request,
                    "kind": "user", "text": asked.body["text"], "provider_id": null,
                },
                "turn": {
                    "id": turn, "request_id": request, "turn_no": 1, "provider_id": "codex",
                    "status": "queued", "error": null, "effect_uncertain": false,
                },
            }),
        )
    }

    /// Its outcome is unknown: a 5xx.
    fn lost() -> (u16, Value) {
        (503, testing::error("internal", "boom"))
    }

    fn open(server: &Server) -> Rc<Room> {
        testing::connect(server);
        crate::room::open(BOT).unwrap();
        crate::room::room(BOT).unwrap()
    }

    /// Sends from the composer or a card, answering the request it makes;
    /// what the call returned and what the server got.
    async fn sent(
        server: &mut Server,
        call: impl std::future::Future<Output = Result<bool, String>>,
        answer: fn(&Received) -> (u16, Value),
    ) -> (Result<bool, String>, Received) {
        let (result, asked) = futures_util::join!(call, async {
            let (asked, reply) = server.next().await;
            reply.send(answer(&asked)).unwrap();
            asked
        });
        (result, asked)
    }

    fn outbox_id(room: &Room) -> Option<Uuid> {
        room.outbox
            .with_untracked(|o| o.unconfirmed_op().map(|op| op.request_id))
    }

    #[test]
    fn a_card_answer_leaves_the_composers_unconfirmed_message_to_resend_under_its_id() {
        testing::run(async {
            let mut server = server();
            let room = open(&server);
            room.pending.set(vec![picked(1, "a.txt")]);
            room.quote.set(Some(Quote {
                author: Author::Bot,
                text: "Earlier".into(),
            }));
            let (result, first) = sent(&mut server, room.send(" Hello ".into()), |_| lost()).await;
            assert_eq!(result, Ok(false));
            let id: Uuid = serde_json::from_value(first.body["request_id"].clone()).unwrap();
            assert_eq!(outbox_id(&room), Some(id));

            let (result, answer) = sent(&mut server, room.send_answer(" Yes ".into()), took).await;
            assert_eq!(result, Ok(true));
            assert_eq!(answer.body["text"], "Yes", "the card's words alone");
            assert_eq!(
                answer.body.get("parts"),
                None,
                "without the composer's files"
            );
            assert_ne!(answer.body["request_id"], first.body["request_id"]);
            // The composer's message stays as it was.
            assert_eq!(outbox_id(&room), Some(id));
            assert_eq!(room.pending.with_untracked(|p| names(p).join(",")), "a.txt");
            assert_eq!(
                room.quote.get_untracked().map(|q| q.text),
                Some("Earlier".to_owned())
            );

            let (result, again) = sent(&mut server, room.send("Hello".into()), took).await;
            assert_eq!(result, Ok(true));
            assert_eq!(again.body["request_id"], first.body["request_id"]);
            assert_eq!(again.body["text"], first.body["text"]);
        });
    }

    #[test]
    fn a_lost_card_answer_says_so_and_repeats_under_its_id() {
        testing::run(async {
            let mut server = server();
            let room = open(&server);
            let (result, first) =
                sent(&mut server, room.send_answer("Yes".into()), |_| lost()).await;
            assert_eq!(result, Err(LOST.to_owned()));
            let (result, again) = sent(&mut server, room.send_answer("Yes".into()), took).await;
            assert_eq!(result, Ok(true));
            assert_eq!(again.body["request_id"], first.body["request_id"]);
            // Other words are another answer.
            let (_, other) = sent(&mut server, room.send_answer("No".into()), took).await;
            assert_ne!(other.body["request_id"], first.body["request_id"]);
        });
    }

    #[test]
    fn a_card_answer_while_one_is_sending_is_refused_and_sends_nothing() {
        testing::run(async {
            let mut server = server();
            let room = open(&server);
            let sending = {
                let room = room.clone();
                spawn(async move { room.send_answer("Yes".into()).await })
            };
            let (asked, reply) = server.next().await;
            assert_eq!(asked.body["text"], "Yes");
            assert_eq!(
                room.send_answer("No".into()).await,
                Err("Your answer is still sending.".to_owned())
            );
            reply.send(took(&asked)).unwrap();
            assert_eq!(sending.await, Ok(true));
            // Nothing else came; the refusal sent nothing.
            timer(std::time::Duration::from_millis(200)).await;
            assert!(!server.waiting());
        });
    }

    use super::super::sends::{self, Delivery};

    /// A server whose new messages and lookups of them the test answers.
    fn looked_up_server() -> Server {
        Server::start(
            |r| {
                (r.method == "POST" && r.path == format!("/v1/bots/{BOT}/turns"))
                    || r.path
                        .starts_with(&format!("/v1/bots/{BOT}/turns/by-request/"))
            },
            |r| {
                if r.path == format!("/v1/bots/{BOT}/conversation?limit=50") {
                    (
                        200,
                        json!({
                            "event_cursor": "srv:bot:1", "items": [], "turns": [],
                            "activity": {"phase": "idle", "active_turn_id": null, "queued_count": 0},
                        }),
                    )
                } else {
                    (503, testing::error("unavailable", "not here"))
                }
            },
        )
    }

    fn deliveries() -> Vec<Delivery> {
        let place = sends::Place::here(BOT).unwrap();
        sends::outbox()
            .with_untracked(|o| o.of(&place).iter().map(|u| u.delivery().clone()).collect())
    }

    fn quote() -> Quote {
        Quote {
            author: Author::Bot,
            text: "Earlier".into(),
        }
    }

    #[test]
    fn a_posted_message_leaves_the_composer_at_once_and_a_lost_one_resends_under_its_id_after_a_lookup()
     {
        testing::run(async {
            let mut server = looked_up_server();
            let room = open(&server);
            room.pending.set(vec![picked(1, "a.txt")]);
            room.quote.set(Some(quote()));
            room.post(" Hello ".into()).unwrap();
            // Its files and quote leave with it, before the server answers.
            assert!(room.pending.with_untracked(Vec::is_empty));
            assert_eq!(room.quote.get_untracked(), None);
            assert_eq!(deliveries(), [Delivery::Sending]);

            let (first, reply) = server.next().await;
            reply.send(lost()).unwrap();
            testing::until("the send is unknown", || {
                matches!(deliveries().as_slice(), [Delivery::Unknown { .. }])
            })
            .await;
            let id = first.body["request_id"].as_str().unwrap().to_owned();

            // A reconnect looks it up; twice looks it up once.
            sends::resolve(BOT);
            sends::resolve(BOT);
            let (lookup, reply) = server.next().await;
            assert_eq!(lookup.path, format!("/v1/bots/{BOT}/turns/by-request/{id}"));
            assert!(matches!(
                deliveries().as_slice(),
                [Delivery::Checking { .. }]
            ));
            reply
                .send((404, testing::error("not_found", "none")))
                .unwrap();

            // Not on the server: sent again, under the same ID.
            let (again, reply) = server.next().await;
            assert_eq!(again.body["request_id"], first.body["request_id"]);
            assert_eq!(again.body["text"], first.body["text"]);
            reply.send(took(&again)).unwrap();
            testing::until("the send is confirmed", || deliveries().is_empty()).await;
            timer(std::time::Duration::from_millis(200)).await;
            assert!(!server.waiting(), "nothing else was sent");
        });
    }

    #[test]
    fn a_switch_of_servers_keeps_a_message_on_its_way_as_unknown() {
        testing::run(async {
            let mut server = looked_up_server();
            let room = open(&server);
            let origin = session::current().unwrap().profile.origin.clone();
            room.post("Hello".into()).unwrap();
            let (_, _reply) = server.next().await;
            session::end_server();
            assert!(matches!(
                deliveries().as_slice(),
                [Delivery::Unknown { .. }]
            ));
            assert!(sends::any_at(origin.as_str()));
            sends::forget("https://other.example");
            assert!(sends::any_at(origin.as_str()));
            sends::forget(origin.as_str());
            assert!(!sends::any_at(origin.as_str()));
        });
    }

    #[test]
    fn a_refused_message_goes_back_to_the_composer_and_one_on_its_way_stays() {
        testing::run(async {
            let mut server = looked_up_server();
            let room = open(&server);
            room.quote.set(Some(quote()));
            room.post("Hello".into()).unwrap();
            let place = sends::Place::here(BOT).unwrap();
            let request = sends::outbox().with_untracked(|o| o.of(&place)[0].request_id);
            // On its way: no Dismiss, no Edit, no second request.
            sends::dismiss(BOT, request);
            assert_eq!(room.edit_unsent(request), None);
            sends::retry(BOT, request).unwrap();
            assert_eq!(deliveries(), [Delivery::Sending]);

            let (_, reply) = server.next().await;
            reply
                .send((400, testing::error("too_long", "Too long.")))
                .unwrap();
            testing::until("the send is refused", || {
                matches!(deliveries().as_slice(), [Delivery::Rejected { .. }])
            })
            .await;
            // A refused message is never resent by a lookup or Retry.
            sends::resolve(BOT);
            sends::retry(BOT, request).unwrap();
            assert!(matches!(
                deliveries().as_slice(),
                [Delivery::Rejected { .. }]
            ));

            assert_eq!(room.edit_unsent(request), Some("Hello".to_owned()));
            assert_eq!(room.quote.get_untracked(), Some(quote()));
            assert!(deliveries().is_empty());
            timer(std::time::Duration::from_millis(200)).await;
            assert!(!server.waiting());
        });
    }
}

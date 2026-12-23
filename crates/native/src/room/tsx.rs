//! What TSX imports for open chats: `Chats`, the transcript, composer and
//! turns of a bot's chat, and `Cards`, the actions of the cards it shows.
//! Each call parses its ids here and runs a method of the room.

use std::collections::BTreeMap;

use nsh_core::prelude::*;

use super::{ChatState, SkillFiles, leased, room};
use crate::ids::{card_key, parse_id};
use crate::mentions::{MentionOffer, Picked};
use crate::scopes::Lease;
use crate::screens::search::TextRange;
use crate::session;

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

/// The values typed, by variable.
fn values(typed: Vec<SecretValue>) -> BTreeMap<String, String> {
    typed.into_iter().map(|v| (v.name, v.value)).collect()
}

/// Open chats: their transcript, composer and actions, by bot. Open one
/// when its page shows and close its lease when the page goes; pages of
/// one bot share the chat.
#[module]
pub struct Chats;

#[module]
impl Chats {
    /// Opens `bot`'s chat: loads its newest page, follows it live and keeps
    /// it read while it is open. The page's lease, to read and close it by.
    pub fn open(bot: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        super::open(parse_id(&bot, "bot")?)
    }

    /// Opens `bot`'s chat as `open` does, read by sight: a reply is read
    /// only once its end shows (`seeing`) while the window has the focus,
    /// and a "New messages" divider sits above what was unread.
    pub fn open_read_when_seen(bot: String, _cx: &mut ModuleCx) -> Result<Lease, String> {
        super::open_read_when_seen(parse_id(&bot, "bot")?)
    }

    /// Keeps `bot`'s chat open after its page goes, as the most recently
    /// used of the few kept warm, so showing it again draws it at once;
    /// also for the bot the pointer rests on.
    pub fn keep_warm(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        super::warm::keep_warm(parse_id(&bot, "bot")?)
    }

    /// Whether the transcript's `"end"` line, after the latest reply, is
    /// in view.
    pub fn seeing(bot: String, shown: bool, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.seeing(shown);
        Ok(())
    }

    /// Closes the page's `lease`; the last closes the chat. A lease closed
    /// already, or from before a switch of servers, closes nothing.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        super::close(lease);
    }

    /// The transcript and composer of the chat `lease` holds, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<ChatState>, String> {
        let (room, page) = leased(lease)?;
        Ok(room.state(page))
    }

    /// Sends `text` with the files picked, replying to the quoted message;
    /// whether the server took it. Clear the field only then, unless the
    /// owner typed meanwhile: a refused or lost message keeps its words.
    pub async fn send(bot: String, text: String) -> Result<bool, String> {
        room(parse_id(&bot, "bot")?)?.send(text).await
    }

    /// Sends `text` with the files picked, replying to the quoted message,
    /// as the desktop does: it leaves the composer at once (empty the
    /// field) and shows in the transcript until the server confirms it;
    /// rejects only when there is nothing to send yet.
    pub fn post(bot: String, text: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.post(text)
    }

    /// Whether the saved server at `origin` has a message sent from here
    /// that it has not confirmed.
    pub fn has_unsent(origin: String) -> bool {
        super::sends::any_at(&origin)
    }

    /// Sends the unconfirmed message `request` again under its request ID
    /// (its line's `unsent.retry`); nothing while it is on its way.
    pub fn retry_unsent(bot: String, request: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let request = parse_id(&request, "message")?;
        super::sends::retry(parse_id(&bot, "bot")?, request)
    }

    /// Drops the unconfirmed message `request` from the transcript.
    pub fn dismiss_unsent(bot: String, request: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let request = parse_id(&request, "message")?;
        super::sends::dismiss(parse_id(&bot, "bot")?, request);
        Ok(())
    }

    /// Takes the refused message `request` back to the composer: its files
    /// and quote return; its words, for the field, or none when it is gone.
    pub fn edit_unsent(
        bot: String,
        request: String,
        _cx: &mut ModuleCx,
    ) -> Result<Option<String>, String> {
        let request = parse_id(&request, "message")?;
        Ok(room(parse_id(&bot, "bot")?)?.edit_unsent(request))
    }

    /// Sends `text` alone, without the composer's files or quote: what the
    /// owner typed on a question card instead of picking an answer. It
    /// skips the card as a new message does; whether the server took it.
    pub async fn send_answer(bot: String, text: String) -> Result<bool, String> {
        room(parse_id(&bot, "bot")?)?.send_answer(text).await
    }

    /// The owner changed the message: forgets why the last send failed.
    pub fn edited(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.edited();
        Ok(())
    }

    /// Stops the bot's turn at work.
    pub async fn stop(bot: String) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.stop().await
    }

    /// Replies to message `item` with the next message, in place of the
    /// earlier reply; none drops the reply. Cited passages stay.
    pub fn reply_to(bot: String, item: Option<String>, _cx: &mut ModuleCx) -> Result<(), String> {
        let item = item.map(|id| parse_id(&id, "message")).transpose()?;
        room(parse_id(&bot, "bot")?)?.reply_to(item);
        Ok(())
    }

    /// Cites `passage`, the part of message `item` the owner selected, in
    /// the next message, with `comment`, what they say of it.
    pub fn cite(
        bot: String,
        item: String,
        passage: String,
        comment: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let item = parse_id(&item, "message")?;
        room(parse_id(&bot, "bot")?)?.cite(item, &passage, &comment)
    }

    /// Changes what the owner says of the cited passage `quote`.
    pub fn comment_quote(
        bot: String,
        quote: String,
        comment: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let quote = parse_id(&quote, "quote")?;
        room(parse_id(&bot, "bot")?)?.comment_quote(quote, &comment);
        Ok(())
    }

    /// Takes quote `quote` out of the next message.
    pub fn remove_quote(bot: String, quote: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let quote = parse_id(&quote, "quote")?;
        room(parse_id(&bot, "bot")?)?.remove_quote(quote);
        Ok(())
    }

    /// Takes every quote out of the next message.
    pub fn clear_quotes(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.clear_quotes();
        Ok(())
    }

    /// Where the passages `cited` from a message show in its plain text
    /// (`TextView.plainText`, or an owner message's words), to mark them.
    pub fn cited_ranges(text: String, cited: Vec<String>) -> Vec<TextRange> {
        cited
            .iter()
            .filter_map(|passage| super::quotes::passage_range(&text, passage))
            .collect()
    }

    /// Reacts to the bot's message `item`: thumbs up, or down.
    pub async fn react(bot: String, item: String, up: bool) -> Result<(), String> {
        let item = parse_id(&item, "message")?;
        room(parse_id(&bot, "bot")?)?.react(item, up).await
    }

    /// Runs a failed turn again; `attempt` is the attempt that failed.
    pub fn retry(
        bot: String,
        turn: String,
        attempt: f64,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let turn = parse_id(&turn, "turn")?;
        room(parse_id(&bot, "bot")?)?.retry(turn, attempt as i64)
    }

    /// Runs routine `routine` again now: "Retry" on the banner of its
    /// latest failed run (`routine.retry`).
    pub async fn retry_routine(bot: String, routine: String) -> Result<(), String> {
        let routine = parse_id(&routine, "routine")?;
        room(parse_id(&bot, "bot")?)?.retry_routine(routine).await
    }

    /// Loads the page before the oldest loaded message.
    pub fn load_older(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.load_older();
        Ok(())
    }

    /// Loads the stretch of messages a `"gap"` line stands for: the
    /// line's `id`.
    pub fn load_gap(bot: String, above: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let above = above
            .parse()
            .map_err(|_| format!("{above} is not a gap."))?;
        room(parse_id(&bot, "bot")?)?.load_gap(above)
    }

    /// Opens or folds the `"quiet"` line with key `key`.
    pub fn toggle_quiet(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.toggle_quiet(&key)
    }

    /// Makes message `item` (at `seq`) part of the transcript, loading the
    /// messages around it when needed and opening the run it is in;
    /// resolves once its line is in the transcript, keyed by `item`.
    pub async fn reveal(bot: String, item: String, seq: f64) -> Result<(), String> {
        let item = parse_id(&item, "message")?;
        let room = room(parse_id(&bot, "bot")?)?;
        room.reveal(item, seq as i64).await
    }

    /// Picks photos (`"photos"`) or files (`"files"`) for the next message
    /// and uploads them at once.
    pub async fn attach(bot: String, from: String) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.attach(from).await
    }

    /// Uploads a picked file that failed again.
    pub fn retry_upload(bot: String, file: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let file = parse_id(&file, "file")?;
        room(parse_id(&bot, "bot")?)?.retry_upload(file);
        Ok(())
    }

    /// Adds a pasted or dropped file, with its bytes, to the next message;
    /// a picture without a name is named `image_N`.
    pub fn attach_data(
        bot: String,
        name: String,
        media_type: String,
        data: Vec<u8>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.attach_data(name, media_type, data);
        Ok(())
    }

    /// Adds the local files of `uris` (`file:` URLs) to the next message.
    pub async fn attach_paths(bot: String, uris: Vec<String>) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.attach_paths(uris).await
    }

    /// Takes a picked file out of the next message; `undoRemove` puts it
    /// back.
    pub fn remove_file(bot: String, file: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let file = parse_id(&file, "file")?;
        room(parse_id(&bot, "bot")?)?.remove_file(file);
        Ok(())
    }

    /// Puts back the file last taken out of the next message, where it was.
    pub fn undo_remove(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.undo_remove();
        Ok(())
    }

    /// The message the owner's reply `item` quotes (its passage numbered
    /// `passage` when it cites several), found among the loaded messages or
    /// by the server's search; rejects when it is gone. Reveal it with
    /// `reveal`.
    pub async fn find_quoted(
        bot: String,
        item: String,
        passage: Option<f64>,
    ) -> Result<QuotedSpot, String> {
        let item = parse_id(&item, "message")?;
        let passage = passage.map(|n| n as usize);
        let (id, seq) = room(parse_id(&bot, "bot")?)?
            .find_quoted(item, passage)
            .await?;
        Ok(QuotedSpot {
            item: id.to_string(),
            seq: seq as f64,
        })
    }

    /// Where a file of the chat is kept on the device, fetched first: for a
    /// thumbnail or the share sheet.
    pub async fn local_file(bot: String, file: String) -> Result<String, String> {
        let file = parse_id(&file, "file")?;
        room(parse_id(&bot, "bot")?)?.local_file(file).await
    }

    /// Opens a file of the chat in the share sheet, where Quick Look,
    /// Files and other apps take it; fetched first.
    pub async fn share_file(bot: String, file: String) -> Result<(), String> {
        let bot = parse_id(&bot, "bot")?;
        let file = parse_id(&file, "file")?;
        let server = session::current()?;
        let path = room(bot)?.local_file(file).await?;
        // A slow download for a server switched away from, or a chat closed
        // meanwhile, opens nothing over what shows now.
        if !session::is_current(&server) || room(bot).is_err() {
            return Ok(());
        }
        // From Rust: the app's cache is not a
        // folder TSX may hand to the share sheet.
        let _ = nsh_extra::share::show(nsh_extra::share::ShareRequest::new().file(path)).await;
        Ok(())
    }

    /// The bots offered for the mention typed at the caret (`start` to
    /// `end`, UTF-16 units) of `text`, at most five.
    pub fn mention_offers(
        text: String,
        start: f64,
        end: f64,
        _cx: &mut ModuleCx,
    ) -> Vec<MentionOffer> {
        crate::mentions::mention_offers(&text, start as u32, end as u32)
    }

    /// `text` with `bot`'s name in place of the mention typed at the caret,
    /// and where the caret goes; none when the field no longer offers it.
    pub fn pick_mention(
        text: String,
        start: f64,
        end: f64,
        bot: String,
        _cx: &mut ModuleCx,
    ) -> Result<Option<Picked>, String> {
        Ok(crate::mentions::pick_mention(
            &text,
            start as u32,
            end as u32,
            parse_id(&bot, "bot")?,
        ))
    }
}

/// The actions of a chat's cards, by the card's key (`ask.key`). The cards
/// themselves come with the chat (`Chats.state`).
#[module]
pub struct Cards;

#[module]
impl Cards {
    /// Answers a question card with the choices picked: one, unless it
    /// takes several.
    pub fn answer_question(
        bot: String,
        key: String,
        choices: Vec<String>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.answer_question(card_key(&key)?, choices)
    }

    /// Picks how long an approval card's approval lasts.
    pub fn choose_approval_scope(
        bot: String,
        key: String,
        choice: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.choose_approval_scope(card_key(&key)?, choice)
    }

    /// Shows an approval card's whole context, or its first lines again.
    pub fn toggle_question_details(
        bot: String,
        key: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.toggle_question_details(card_key(&key)?)
    }

    /// Sends a draft card's draft as it is shown: approves it, or once its
    /// turn has ended asks the bot in the chat to send it. Confirm first.
    pub fn send_draft(
        bot: String,
        key: String,
        version: f64,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.send_draft(card_key(&key)?, version as i64)
    }

    /// Approves a draft card's draft and every later one of its kind, at the
    /// version shown. Confirm first.
    pub fn approve_draft_always(
        bot: String,
        key: String,
        version: f64,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.approve_draft_always(card_key(&key)?, version as i64)
    }

    /// Stops approving a settled draft's kind always (a draft receipt's `id`).
    pub async fn stop_approving_always(bot: String, draft: String) -> Result<(), String> {
        let draft = parse_id(&draft, "draft")?;
        room(parse_id(&bot, "bot")?)?
            .stop_approving_always(draft)
            .await
    }

    /// Sends a card's request whose outcome is unknown again, unchanged.
    pub fn retry_card(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.retry_card(card_key(&key)?)
    }

    /// Discards a draft card's draft.
    pub fn discard_draft(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.discard_draft(card_key(&key)?)
    }

    /// Saves the owner's edits to a draft; whether there was anything to
    /// save. The card shows the new version once the server has it.
    pub fn edit_draft(
        bot: String,
        key: String,
        version: f64,
        subject: Option<String>,
        body: String,
        _cx: &mut ModuleCx,
    ) -> Result<bool, String> {
        room(parse_id(&bot, "bot")?)?.edit_draft(card_key(&key)?, version as i64, subject, body)
    }

    /// Forgets a card's last request, as Cancel in its editor does.
    pub fn reset_card(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.reset_card(card_key(&key)?);
        Ok(())
    }

    /// Saves a secret card's values in the server's vault, or declines it
    /// with none. The card keeps no copy of them.
    pub fn answer_secret(
        bot: String,
        key: String,
        values: Option<Vec<SecretValue>>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.answer_secret(card_key(&key)?, values.map(self::values))
    }

    /// Saves a secret card's values with the Vault description and website
    /// host as edited. The card keeps no copy of them.
    pub fn save_secret(
        bot: String,
        key: String,
        description: String,
        website: String,
        values: Vec<SecretValue>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.save_secret(
            card_key(&key)?,
            description,
            website,
            self::values(values),
        )
    }

    /// Marks a notice card handled.
    pub fn dismiss_notice(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.dismiss_notice(card_key(&key)?)
    }

    /// Replies to a notice card with `words`, quoting it; a reply whose
    /// answer was lost is sent again as it was.
    pub async fn reply_notice(bot: String, key: String, words: String) -> Result<bool, String> {
        let key = card_key(&key)?;
        room(parse_id(&bot, "bot")?)?.reply_notice(key, words).await
    }

    /// Picks who may use a skill: `"all"` bots or only this `"bot"`.
    pub fn set_skill_scope(
        bot: String,
        key: String,
        scope: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.set_skill_scope(card_key(&key)?, &scope)
    }

    /// Installs a skill with the keys typed: every one, or none to add them
    /// later. A lost install is sent again as it was. Whether it went:
    /// then clear the fields.
    pub fn install_skill(
        bot: String,
        key: String,
        keys: Vec<SecretValue>,
        _cx: &mut ModuleCx,
    ) -> Result<bool, String> {
        room(parse_id(&bot, "bot")?)?.install_skill(card_key(&key)?, values(keys))
    }

    /// Declines a skill.
    pub fn decline_skill(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.decline_skill(card_key(&key)?)
    }

    /// A skill card's files to review, fetched by the server.
    pub async fn skill_files(bot: String, key: String) -> Result<SkillFiles, String> {
        let key = card_key(&key)?;
        room(parse_id(&bot, "bot")?)?.skill_files(key).await
    }

    /// Creates a Telegram or Discord connection with `token`, then finishes
    /// the setup with it. Clear the field.
    pub fn connect_social(
        bot: String,
        key: String,
        token: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.connect_social(card_key(&key)?, token)
    }

    /// Finishes a setup with `connection`: one already connected, or
    /// WhatsApp's once linked.
    pub fn use_connection(
        bot: String,
        key: String,
        connection: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let connection = parse_id(&connection, "connection")?;
        room(parse_id(&bot, "bot")?)?.use_connection(card_key(&key)?, connection)
    }

    /// Declines a social setup.
    pub fn decline_social(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.decline_social(card_key(&key)?)
    }

    /// Asks WhatsApp for a new code.
    pub fn new_pairing(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.new_pairing(card_key(&key)?)
    }

    /// Does what a connection card's main button says; `password` is the
    /// app-specific password field's, when it shows. Clear the field.
    pub fn connection_press(
        bot: String,
        key: String,
        password: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.connection_press(card_key(&key)?, password)
    }

    /// Opens a connection card's sign-in page again while it waits on it.
    pub async fn reopen_sign_in(bot: String, key: String) -> Result<(), String> {
        let key = card_key(&key)?;
        room(parse_id(&bot, "bot")?)?.reopen_sign_in(key).await
    }

    /// Declines a connection card.
    pub fn decline_connection(bot: String, key: String, _cx: &mut ModuleCx) -> Result<(), String> {
        room(parse_id(&bot, "bot")?)?.decline_connection(card_key(&key)?)
    }
}

/// Where a quoted message is, for `reveal`.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct QuotedSpot {
    pub item: String,
    pub seq: f64,
}

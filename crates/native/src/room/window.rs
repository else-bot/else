//! What of the transcript is loaded and shown: the stretches not loaded
//! between loaded messages (a gap row loads its newest page), the window
//! loaded around a message Find shows, and the no-news routine runs the
//! owner opened.

use else_client::model::Conversation;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::Room;
use crate::conversation::Row;
use crate::session;

/// Messages one press on a gap row loads.
const GAP_PAGE: i64 = 50;
/// Messages loaded on each side of a message Find shows that is not
/// loaded yet.
const NEIGHBOURS: i64 = 5;

/// Loading a stretch not loaded yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum GapLoad {
    #[default]
    Idle,
    /// Loading the stretch below the loaded item with this seq.
    Loading(i64),
    /// The last load failed, and why.
    Failed(String),
}

impl Room {
    /// Opens or folds the no-news routine line with key `key`.
    pub(crate) fn toggle_quiet(&self, key: &str) -> Result<(), String> {
        let runs = self
            .find_shown_row(|row| match row {
                Row::Quiet { runs, .. } if row.key() == key => Some(runs),
                _ => None,
            })
            .ok_or_else(|| "These runs are no longer shown.".to_owned())?;
        self.unfolded.update(|unfolded| unfolded.toggle(&runs));
        Ok(())
    }

    /// The first row shown now, folds applied, that `pick` takes.
    fn find_shown_row<T>(&self, pick: impl FnMut(Row) -> Option<T>) -> Option<T> {
        let unfolded = self.unfolded.get_untracked();
        self.chat.with_untracked(|c| {
            let conversation = c.conversation()?;
            crate::conversation::fold::quiet(
                crate::conversation::rows(conversation),
                conversation,
                &unfolded,
            )
            .into_iter()
            .find_map(pick)
        })
    }

    /// Loads the newest page of the stretch not loaded just below the
    /// loaded item `above`. One load runs at a time.
    pub(crate) fn load_gap(&self, above: i64) -> Result<(), String> {
        if matches!(self.gap.get_untracked(), GapLoad::Loading(_)) {
            return Ok(());
        }
        let below = self
            .chat
            .with_untracked(|c| {
                c.conversation()
                    .filter(|conversation| conversation.gap_below(above).is_some())
                    .map(|conversation| conversation.loaded_around(above).0)
            })
            .ok_or_else(|| "These messages are loaded already.".to_owned())?;
        let client = session::current()?.client.clone();
        let (bot, chat, gap) = (self.bot, self.chat, self.gap);
        gap.set(GapLoad::Loading(above));
        spawn(async move {
            let page = client
                .window(bot, above - 1, (GAP_PAGE, 0), (below, Some(above)))
                .await;
            let state = match page {
                Ok(page) => {
                    merge(chat, |c| c.merge_window(page, below, Some(above)));
                    GapLoad::Idle
                }
                Err(err) => GapLoad::Failed(format!(
                    "Couldn't load earlier messages: {}",
                    session::redact_keys(err.to_string())
                )),
            };
            // The chat may have closed meanwhile.
            gap.try_set(state);
        });
        Ok(())
    }

    /// Makes message `item` (seq `seq`) part of the transcript, loading
    /// the messages around it when it is not loaded, and opens the no-news
    /// run it is in. Resolves once it is shown.
    pub(crate) async fn reveal(&self, item: Uuid, seq: i64) -> Result<(), String> {
        let client = session::current()?.client.clone();
        // A load that lands between asking and merging changes what is
        // loaded there; the window is asked for again, once.
        for _ in 0..2 {
            let Some(around) = self.chat.with_untracked(|c| {
                let conversation = c.conversation()?;
                Some(
                    conversation
                        .item(item)
                        .is_none()
                        .then(|| conversation.loaded_around(seq)),
                )
            }) else {
                return Err("This chat is still loading.".to_owned());
            };
            let Some(around) = around else {
                self.open_run_of(item);
                return Ok(());
            };
            let window = client
                .clone()
                .window(self.bot, seq, (NEIGHBOURS, NEIGHBOURS), around)
                .await
                .map_err(|err| {
                    format!(
                        "Couldn't load that message: {}",
                        session::redact_keys(err.to_string())
                    )
                })?;
            merge(self.chat, |c| c.merge_window(window, around.0, around.1));
        }
        if self.chat.with_untracked(|c| {
            c.conversation()
                .is_some_and(|conversation| conversation.item(item).is_some())
        }) {
            self.open_run_of(item);
            Ok(())
        } else {
            Err("That message is no longer in this chat.".to_owned())
        }
    }

    fn open_run_of(&self, item: Uuid) {
        let turn = self.chat.with_untracked(|c| {
            let conversation = c.conversation()?;
            let turn = conversation.item(item)?.turn_id;
            conversation.no_news(turn).then_some(turn)
        });
        if let Some(turn) = turn {
            self.unfolded.update(|unfolded| unfolded.open_run(turn));
        }
    }
}

/// Merges a loaded window into the chat's conversation, unless the chat
/// closed or has none.
fn merge(chat: Signal<session::Chat>, f: impl FnOnce(&mut Conversation) -> bool) {
    session::try_update(chat, |c| {
        if let Some(conversation) = c.conversation_mut() {
            f(conversation);
        }
    });
}

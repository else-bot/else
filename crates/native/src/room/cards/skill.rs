//! A skill install's card: what the skill is and where it comes from, who
//! may use it, and the keys it needs. Typed keys reach Rust only with the
//! install that sends them, and the request drops them once the server
//! accepted it.

use std::collections::BTreeMap;

use else_client::request::Request;
use else_wire::skills::{SkillInstall, SkillScope};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::{AskItem, CardState};
use crate::asks::skill::{self, Answer};
use crate::conversation::{Ask, AskKey};
use crate::room::Room;
use crate::session;

#[derive(Clone, Copy)]
pub(in crate::room) struct SkillState {
    pub(super) request: Signal<Request<Answer>>,
    scope: Signal<SkillScope>,
}

impl SkillState {
    pub(super) fn make() -> Self {
        Self {
            request: signal(Request::Idle),
            scope: signal(SkillScope::All),
        }
    }
}

/// A skill install's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillCard {
    /// What the skill does.
    pub description: String,
    /// "Why: …", what the bot gave as its reason.
    pub why: Option<String>,
    /// Where it comes from: repo / path @ commit.
    pub source: String,
    /// "3 files · 4.2 kB".
    pub files: String,
    /// How many scripts run code, when any do.
    pub scripts: Option<String>,
    /// The second scope's label: "Only <bot>".
    pub only: String,
    /// The scope picked: `"all"` or `"bot"`.
    pub scope: String,
    /// The keys it needs, one masked field each.
    pub keys: Vec<String>,
    /// A chip for each key: "Needs GITHUB_TOKEN".
    pub needs: Vec<String>,
    /// What the key fields' note says, when there are any.
    pub keys_note: Option<String>,
    /// What the install button says.
    pub install_label: String,
}

/// One file of a skill to review.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillFileItem {
    /// Its path in the skill.
    pub path: String,
    /// Its size, and whether it runs code.
    pub detail: String,
    /// Its text, when the server fetched it: what the file's page shows.
    pub body: Option<String>,
}

/// A skill's files, as the server fetched them from its source.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillFiles {
    /// The files, in the install's order.
    pub files: Vec<SkillFileItem>,
    /// "From repo / path @ commit".
    pub footer: String,
}

pub(super) fn show(item: &mut AskItem, install: &SkillInstall, state: &SkillState, name: &str) {
    let scope = state.scope.get();
    let resend = state
        .request
        .with(|r| matches!(r.unconfirmed_op(), Some(Answer::Install { .. })));
    item.kind = "skill".into();
    item.id = install.id.to_string();
    item.eyebrow = "WANTS TO INSTALL A SKILL".into();
    item.title = install.name.clone();
    item.skill = Some(SkillCard {
        description: install.description.clone(),
        why: (!install.reason.trim().is_empty()).then(|| format!("Why: {}", install.reason)),
        source: install.source.label(),
        files: skill::files_line(&install.files),
        scripts: skill::scripts_line(&install.files),
        only: format!("Only {name}"),
        scope: match scope {
            SkillScope::Bot => "bot",
            SkillScope::All | SkillScope::Unknown => "all",
        }
        .into(),
        keys: install.env.clone(),
        needs: install
            .env
            .iter()
            .map(|var| format!("Needs {var}"))
            .collect(),
        keys_note: (!install.env.is_empty()).then(|| skill::keys_note(&install.secret)),
        install_label: skill::install_label(scope, resend, name),
    });
}

impl Room {
    /// The bot's name, as "Only …" and "Install for …" say it.
    pub(super) fn bot_name(&self) -> String {
        session::bots().with_untracked(|b| {
            b.list
                .iter()
                .find(|it| it.id == self.bot)
                .map_or_else(|| "this bot".to_owned(), |it| it.name.clone())
        })
    }

    fn skill(&self, key: AskKey) -> Result<(Box<SkillInstall>, SkillState), String> {
        match self.card(key)? {
            (Ask::Skill(install), CardState::Skill(state)) => Ok((install, state)),
            _ => Err("This card is another kind.".into()),
        }
    }

    /// Picks who may use the skill: `"all"` bots or only this `"bot"`.
    pub fn set_skill_scope(&self, key: AskKey, scope: &str) -> Result<(), String> {
        let (_, state) = self.skill(key)?;
        if state.request.with_untracked(Request::busy) {
            return Ok(());
        }
        state.scope.set(match scope {
            "bot" => SkillScope::Bot,
            _ => SkillScope::All,
        });
        Ok(())
    }

    fn answer_skill(&self, install: Uuid, state: SkillState, answer: Answer) -> Result<(), String> {
        let client = session::current()?.client.clone();
        let (bot, request) = (self.bot, state.request);
        self.owner.run(|| {
            session::submit(
                request,
                answer,
                move |answer| async move {
                    client
                        .answer_skill_install(bot, install, answer.approval())
                        .await
                        .map(drop)
                },
                // Accepted, the card keeps no copy of the keys while it
                // waits for the server's update to replace it.
                move |()| {
                    session::try_update(request, |r| {
                        if let Request::Accepted(answer) = r {
                            answer.forget_keys();
                        }
                    });
                },
            );
        });
        Ok(())
    }

    /// Installs the skill for the scope picked, with every key typed or
    /// none. An install whose answer was lost goes again exactly as sent,
    /// whatever the fields hold now: they were cleared with it. Whether it
    /// went: keys filled in only partly stay in their fields, and the card
    /// says why.
    pub fn install_skill(
        &self,
        key: AskKey,
        typed: BTreeMap<String, String>,
    ) -> Result<bool, String> {
        let (install, state) = self.skill(key)?;
        let unconfirmed = state.request.with_untracked(|r| match r.unconfirmed_op() {
            Some(op @ Answer::Install { .. }) => Some(op.clone()),
            _ => None,
        });
        if let Some(op) = unconfirmed {
            return self.answer_skill(install.id, state, op).map(|()| true);
        }
        match skill::keys(&install.env, &typed) {
            Ok(keys) => {
                let scope = state.scope.get_untracked();
                self.answer_skill(install.id, state, Answer::Install { scope, keys })
                    .map(|()| true)
            }
            Err(message) => {
                state.request.update(|r| r.reject(message));
                Ok(false)
            }
        }
    }

    /// Declines the skill.
    pub fn decline_skill(&self, key: AskKey) -> Result<(), String> {
        let (install, state) = self.skill(key)?;
        self.answer_skill(install.id, state, Answer::Decline)
    }

    /// Loads the files of the skill card `key` to review.
    pub async fn skill_files(&self, key: AskKey) -> Result<SkillFiles, String> {
        let Ask::Skill(install) = self.ask(key)? else {
            return Err("This card is another kind.".into());
        };
        let client = session::current()?.client.clone();
        let mut contents = client
            .skill_install(self.bot, install.id)
            .await
            .map_err(|err| session::redact_keys(err.to_string()))?
            .contents;
        Ok(SkillFiles {
            files: install
                .files
                .iter()
                .map(|file| SkillFileItem {
                    path: file.path.clone(),
                    detail: skill::file_detail(file),
                    body: contents.remove(&file.path),
                })
                .collect(),
            footer: format!("From {}", install.source.label()),
        })
    }
}

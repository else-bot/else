//! A question's card: its choices, and the answer that settles it.

use else_wire::questions::{Question, QuestionAnswer, QuestionKind};
use nsh_core::prelude::*;

use super::{AskItem, CardOp, CardState};
use crate::conversation::{Ask, AskKey};
use crate::room::Room;

/// A choice of a question.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ChoiceItem {
    /// What `answerQuestion` takes.
    pub id: String,
    /// What it says.
    pub label: String,
    /// `"prominent"`, `"prominent-destructive"` or `"plain"`.
    pub fill: String,
}

/// A question's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct QuestionCard {
    /// What the bot adds under its question.
    pub context: Option<String>,
    /// Its choices.
    pub choices: Vec<ChoiceItem>,
    /// Several may be picked, then Submit.
    pub multiple: bool,
}

pub(super) fn show(item: &mut AskItem, question: &Question) {
    let approval = question.kind != QuestionKind::Choice;
    item.kind = "question".into();
    item.id = question.id.to_string();
    item.eyebrow = if approval {
        "NEEDS YOUR APPROVAL"
    } else {
        "QUESTION"
    }
    .into();
    item.title = question.title.clone();
    item.question = Some(QuestionCard {
        context: question.context.clone().filter(|c| !c.trim().is_empty()),
        choices: question
            .choices
            .iter()
            .enumerate()
            .map(|(index, choice)| ChoiceItem {
                id: choice.id.clone(),
                label: choice.label.clone(),
                fill: match (
                    approval && index == 0 && !question.multiple,
                    question.kind == QuestionKind::Destructive,
                ) {
                    (true, true) => "prominent-destructive",
                    (true, false) => "prominent",
                    (false, _) => "plain",
                }
                .into(),
            })
            .collect(),
        multiple: question.multiple,
    });
}

impl Room {
    /// Answers a question with the choices picked (one, unless it takes
    /// several).
    pub fn answer_question(&self, key: AskKey, choices: Vec<String>) -> Result<(), String> {
        let (Ask::Question(question), CardState::Plain { request }) = self.card(key)? else {
            return Err("This card is not a question.".into());
        };
        let answer = if question.multiple {
            QuestionAnswer::Multiple(choices)
        } else {
            QuestionAnswer::Single(choices.into_iter().next().ok_or("Pick a choice first.")?)
        };
        self.submit_card(
            request,
            CardOp::Answer(question.id, answer),
            self.bot,
            || {},
        )
    }
}

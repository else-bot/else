//! A question's card: its choices, and the answer that settles it.

use else_client::request::Request;
use else_wire::questions::{Question, QuestionAnswer, QuestionKind};
use nsh_core::prelude::*;

use super::approval::{self, ApprovalCard};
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
    /// The letter its row leads with ("A"), as the GPUI card keys it.
    pub letter: String,
}

/// The row under a question's choices where the owner types an answer of
/// their own, sent as a message.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct WriteIn {
    /// The letter after the last choice's; none without choices.
    pub letter: Option<String>,
    /// What the empty field says.
    pub placeholder: String,
}

/// A question's card.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct QuestionCard {
    /// What the bot adds under its question.
    pub context: Option<String>,
    /// The context as Markdown, when its light markup formats.
    pub context_markdown: Option<String>,
    /// Its choices.
    pub choices: Vec<ChoiceItem>,
    /// Several may be picked, then Submit.
    pub multiple: bool,
    /// It asks for an approval: its choices are buttons, not lettered rows.
    pub approval: bool,
    /// A field for an answer of the owner's own; none for an approval or
    /// a question taking several answers.
    pub write_in: Option<WriteIn>,
    /// The card's footer: how to answer it.
    pub hint: String,
    /// An approval's card, as the desktop draws it.
    pub approval_card: Option<ApprovalCard>,
}

/// What the owner did on a question's card so far: the approval scope
/// picked, whether its whole context shows, and its answer in flight.
pub(super) type Picked<'a> = (Option<&'a str>, bool, &'a Request<CardOp>);

/// The letter a row with choice `id` leads with.
fn letter(id: &str) -> String {
    id.to_uppercase()
}

/// The write-in of a pending choice question taking one answer.
fn write_in(question: &Question) -> Option<WriteIn> {
    if question.kind != QuestionKind::Choice || question.multiple {
        return None;
    }
    let next = question
        .choices
        .last()
        .and_then(|c| c.id.chars().next())
        .and_then(|c| char::from_u32(c as u32 + 1))
        .map(|c| letter(&c.to_string()));
    Some(WriteIn {
        letter: next,
        placeholder: if question.choices.is_empty() {
            "Write your answer"
        } else {
            "Type your own answer"
        }
        .into(),
    })
}

/// How to answer, under the card, as the GPUI card says it.
fn hint(question: &Question, bot: &str) -> String {
    if question.multiple {
        "Choose one or more, then click Done. Sending a new message skips this.".to_owned()
    } else if question.choices.is_empty() {
        format!("Your answer is sent as a message, and {bot} continues from it.")
    } else {
        "Choose an answer or type your own. Sending a new message skips this.".to_owned()
    }
}

pub(super) fn show(item: &mut AskItem, question: &Question, bot: &str, picked: Picked) {
    let (scope, expanded, request) = picked;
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
        context_markdown: approval::context(question).and_then(|c| c.markdown),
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
                letter: letter(&choice.id),
            })
            .collect(),
        multiple: question.multiple,
        approval,
        write_in: write_in(question),
        hint: if approval {
            String::new()
        } else {
            hint(question, bot)
        },
        approval_card: approval.then(|| approval::card(question, bot, scope, expanded, request)),
    });
}

impl Room {
    /// Answers a question with the choices picked (one, unless it takes
    /// several).
    pub fn answer_question(&self, key: AskKey, choices: Vec<String>) -> Result<(), String> {
        let (Ask::Question(question), CardState::Question { request, .. }) = self.card(key)? else {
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

    /// Picks how long an approval lasts; ignored while its answer is under
    /// way.
    pub fn choose_approval_scope(&self, key: AskKey, choice: String) -> Result<(), String> {
        let (Ask::Question(_), CardState::Question { request, scope, .. }) = self.card(key)? else {
            return Err("This card is not a question.".into());
        };
        if !request.with(Request::busy) {
            scope.set(Some(choice));
        }
        Ok(())
    }

    /// Shows a long approval's whole context, or only its first lines again.
    pub fn toggle_question_details(&self, key: AskKey) -> Result<(), String> {
        let (Ask::Question(_), CardState::Question { expanded, .. }) = self.card(key)? else {
            return Err("This card is not a question.".into());
        };
        expanded.update(|open| *open = !*open);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn question(kind: &str, choices: &[&str], multiple: bool) -> Question {
        serde_json::from_value(json!({
            "id": uuid::Uuid::nil(), "kind": kind, "title": "Which focus?",
            "choices": choices.iter().enumerate().map(|(i, label)| json!({
                "id": ((b'a' + i as u8) as char).to_string(), "label": label,
            })).collect::<Vec<_>>(),
            "multiple": multiple, "status": "pending",
        }))
        .unwrap()
    }

    fn card(question: &Question) -> QuestionCard {
        let mut item = AskItem::default();
        show(
            &mut item,
            question,
            "Research",
            (None, false, &Request::Idle),
        );
        item.question.unwrap()
    }

    #[test]
    fn a_choice_question_letters_its_rows_and_offers_the_next_letter_to_type_in() {
        let asked = card(&question(
            "choice",
            &["Retrieval", "Long context", "Cost"],
            false,
        ));
        let letters: Vec<_> = asked.choices.iter().map(|c| c.letter.as_str()).collect();
        assert_eq!(letters, ["A", "B", "C"]);
        assert_eq!(
            asked.write_in,
            Some(WriteIn {
                letter: Some("D".into()),
                placeholder: "Type your own answer".into(),
            })
        );
        assert_eq!(
            asked.hint,
            "Choose an answer or type your own. Sending a new message skips this."
        );
        assert!(!asked.approval);
    }

    #[test]
    fn several_answers_take_no_write_in_and_an_open_question_only_one() {
        let several = card(&question("choice", &["A", "B"], true));
        assert_eq!(several.write_in, None);
        assert_eq!(
            several.hint,
            "Choose one or more, then click Done. Sending a new message skips this."
        );
        let open = card(&question("choice", &[], false));
        assert_eq!(
            open.write_in,
            Some(WriteIn {
                letter: None,
                placeholder: "Write your answer".into(),
            })
        );
        assert_eq!(
            open.hint,
            "Your answer is sent as a message, and Research continues from it."
        );
    }

    #[test]
    fn an_approval_keeps_its_buttons() {
        let approval = card(&question("external", &["Allow", "Deny"], false));
        assert!(approval.approval);
        assert_eq!(approval.write_in, None);
        assert_eq!(approval.hint, "");
    }
}

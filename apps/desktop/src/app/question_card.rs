//! A bot's question to the owner, shown as a card in the conversation: the
//! question or the action to approve, optional context such as a draft or
//! the exact command, and one button per choice. The server records the
//! answer; the card follows the turn's events, so an answer given elsewhere,
//! a newer owner message (skipped), or the turn ending (withdrawn) disables
//! it here too. A click on a card the server already settled is refused.

use crate::app::conversation::ConversationView;
use crate::app::transcript::CardKey;
use crate::controls::{Control as _, Scale, Tier};
use else_wire::questions::{Question, QuestionAnswer, QuestionKind, QuestionStatus, QuestionUse};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::FocusableExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, Theme, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashMap;
use uuid::Uuid;

use super::card_markdown::{self, CardText};
use super::message_row::CardPlacement;
use super::{ElseApp, RowKey};
use crate::api::ClientError;
use crate::model::{
    APPROVE, APPROVE_FOREVER, APPROVE_ROUTINE, APPROVE_RULES, APPROVE_TASK, APPROVE_TOOL, DENY,
};
use else_client::request::{Request, Settle};

mod approval;
pub(super) mod choice;
pub(super) mod connection;

/// Which part of a card's context a formatted view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Extent {
    Whole,
    /// The first lines a long approval shows before "Show all".
    Preview,
}

/// A card context that shows as markdown, parsed once per question.
pub(super) struct FormattedContext {
    state: Entity<TextViewState>,
    _parsed: Subscription,
}

/// The answer picked on a card, and the request that sends it. `Accepted`
/// means the server recorded it and the stream settles the card next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QuestionForm {
    pub(super) answer: QuestionAnswer,
    pub(super) state: Request<()>,
}

impl QuestionForm {
    fn locks(&self) -> bool {
        self.state.busy()
    }
}

fn outcome(question: &Question, bot_name: &str) -> String {
    use super::message_row::stamp;
    let decision = decision(question, bot_name);
    match question.used {
        Some(QuestionUse::Completed { at }) => format!("{decision} Ran at {}.", stamp(at)),
        Some(QuestionUse::Error { at }) => {
            format!("{decision} Tried at {}; it returned an error.", stamp(at))
        }
        Some(QuestionUse::Started { at }) => {
            format!(
                "{decision} Started at {}; no result recorded yet.",
                stamp(at)
            )
        }
        Some(QuestionUse::Unknown) | None => decision,
    }
}

fn decision(question: &Question, bot_name: &str) -> String {
    match question.status {
        QuestionStatus::Answered => match (question.is_approval(), question.answer.as_ref().and_then(QuestionAnswer::single)) {
            (true, Some(APPROVE)) => "Approved once.".into(),
            (true, Some(APPROVE_FOREVER)) => {
                format!("Approved, and destructive actions are always allowed for {bot_name}.")
            }
            (true, Some(APPROVE_ROUTINE)) => format!(
                "Approved. {} are allowed for this routine's saved task on future runs.",
                if question.kind == QuestionKind::External {
                    "External computer and host actions"
                } else {
                    "Destructive actions"
                }
            ),
            (true, Some(APPROVE_TOOL)) => {
                question.mcp_tool_scope().map_or_else(
                    || "Approved. This tool and action type are allowed from now on.".into(),
                    |(integration, tool)| format!("Always allowed for this bot: {integration} · {tool} for this action type."),
                )
            }
            (true, Some(APPROVE_TASK)) => question.task_scope().map_or_else(
                || "Approved. This task and action type are allowed in future chats and scheduled routine runs of this bot.".into(),
                |scope| format!("Always allowed for this bot: {} on {}.", scope.task, scope.target),
            ),
            (true, Some(APPROVE_RULES)) => question.rule_update().map_or_else(
                || format!("Approved, and rule changes passed on by that bot are always allowed for {bot_name}."),
                |rule| format!(
                    "Approved, and rule changes passed on by {} are always allowed for {}.",
                    rule.from_bot_name, rule.bot_name
                ),
            ),
            (true, Some(DENY)) => "Denied.".into(),
            _ => format!(
                "You chose {}.",
                question
                    .chosen()
                    .map(|c| c.label.clone())
                    .unwrap_or_default()
            ),
        },
        QuestionStatus::Skipped => {
            "Skipped: you sent a new message instead. Nothing was approved.".into()
        }
        QuestionStatus::Cancelled => "Withdrawn: the request ended before you answered.".into(),
        QuestionStatus::Pending | QuestionStatus::Unknown => String::new(),
    }
}

fn letter(choice_id: &str) -> String {
    choice_id.to_uppercase()
}

impl ConversationView {
    fn toggle_question_details(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let card = self.cards.question_mut(id);
        card.expanded = !card.expanded;
        self.remeasure_row(RowKey::Card(CardKey::Question(id)), cx);
    }

    /// Keeps one entry per loaded question, and drops what a question
    /// keeps only while it is pending once it settles.
    pub(super) fn sync_question_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending: HashMap<Uuid, bool> = self
            .conversation
            .iter()
            .flat_map(|c| c.questions())
            .map(|q| (q.id, q.is_pending()))
            .collect();
        self.cards
            .questions
            .retain(|id, _| pending.contains_key(id));
        for (id, pending) in pending {
            let card = self.cards.question_mut(id);
            if !pending {
                card.submit = None;
                card.scope = None;
                card.connection = None;
            }
        }
        self.sync_write_ins(window, cx);
        self.sync_card_contexts(cx);
        self.sync_connections(window, cx);
    }

    /// Parses each question context that formats, so its card measures
    /// with the formatted height once the background parse finishes.
    pub(super) fn sync_card_contexts(&mut self, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        for question in self.conversation.iter().flat_map(|c| c.questions()) {
            if question.rule_update().is_some() {
                continue;
            }
            let Some(context) = &question.context else {
                continue;
            };
            let text = if question.is_approval() {
                CardText::Action
            } else {
                CardText::Prose
            };
            let Some(source) = text.markdown(context) else {
                continue;
            };
            wanted.push(((question.id, Extent::Whole), source));
            if let Some(short) = question
                .is_approval()
                .then(|| approval::preview(context))
                .flatten()
                .and_then(|short| card_markdown::restricted(&short))
            {
                wanted.push(((question.id, Extent::Preview), short));
            }
        }
        for (id, card) in &mut self.cards.questions {
            card.contexts
                .retain(|extent, _| wanted.iter().any(|(key, _)| *key == (*id, *extent)));
        }
        for ((id, extent), source) in wanted {
            let card = self.cards.question_mut(id);
            if card.contexts.contains_key(&extent) {
                continue;
            }
            let state = cx.new(|cx| TextViewState::markdown(&source, cx));
            let row = RowKey::Card(CardKey::Question(id));
            let _parsed = cx.observe(&state, move |app, _, cx| app.remeasure_row(row, cx));
            card.contexts
                .insert(extent, FormattedContext { state, _parsed });
        }
    }

    /// The formatted view of a question's context, or `None` when the
    /// context shows as its exact characters.
    fn formatted_context(
        &self,
        id: Uuid,
        extent: Extent,
        ink: Hsla,
        code_background: Hsla,
        cx: &App,
    ) -> Option<AnyElement> {
        let context = self.cards.questions.get(&id)?.contexts.get(&extent)?;
        Some(
            super::row_text::card_markdown_view(&context.state, ink, code_background, cx)
                .into_any_element(),
        )
    }

    fn answer_question(
        &mut self,
        question: Uuid,
        answer: QuestionAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (client, app) = (self.client.clone(), self.app.clone());
        let bot = self.bot_id;
        let pending = self
            .conversation
            .as_ref()
            .and_then(|c| c.question(question))
            .is_some_and(Question::is_pending);
        if !pending || self.cards.submit(question).is_some_and(QuestionForm::locks) {
            return;
        }
        let card = self.cards.question_mut(question);
        card.expanded = false;
        let form = card.submit.insert(QuestionForm {
            answer: answer.clone(),
            state: Request::Idle,
        });
        let Some(attempt) = form.state.begin(()) else {
            return;
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = client.answer_question(bot, question, answer).await;
            if let Err(err) = &result {
                super::report_unauthorized(&app, err, cx);
            }
            let _ = this.update(cx, |app, cx| {
                app.question_answered(question, attempt, result, cx)
            });
        });
        task.detach();
        self.remeasure_row(RowKey::Card(CardKey::Question(question)), cx);
    }

    fn question_answered(
        &mut self,
        question: Uuid,
        attempt: Uuid,
        result: Result<(), ClientError>,
        cx: &mut Context<Self>,
    ) {
        let outcome = self
            .cards
            .questions
            .get_mut(&question)
            .and_then(|card| card.submit.as_mut())
            .map_or(Settle::Stale, |submit| {
                submit.state.settle_as(attempt, &result, |err| match err {
                    ClientError::Api { code, message, .. }
                        if code == "routine_changed" || code == "rule_changed" =>
                    {
                        message.clone()
                    }
                    ClientError::Api { status: 409, .. } => {
                        "This card was already answered, skipped, or withdrawn. Nothing changed."
                            .into()
                    }
                    err => err.to_string(),
                })
            });
        let _ = self.settle_card(CardKey::Question(question), outcome, cx);
    }

    pub(super) fn render_question_card(
        &self,
        id: Uuid,
        placement: CardPlacement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(question) = self.conversation.as_ref().and_then(|c| c.question(id)) else {
            return div().into_any_element();
        };
        let submit = self.cards.submit(id);
        let bot_name = self
            .inputs
            .bots
            .iter()
            .find(|b| b.id == self.bot_id)
            .map(|b| b.name.clone())
            .unwrap_or_default();
        let waiting = question.is_pending() && !submit.is_some_and(QuestionForm::locks);
        let card = if !question.is_approval() {
            self.render_choice_card(question, submit, &bot_name, placement, window, cx)
        } else if question.mcp_connection().is_some() || question.email_connection().is_some() {
            self.render_connection_card(question, &bot_name, cx)
        } else {
            self.render_approval_card(question, submit, &bot_name, cx)
        };
        if waiting {
            self.sighted(RowKey::Card(CardKey::Question(id)), card)
        } else {
            card
        }
    }
}

impl ElseApp {
    /// The conversation rows still waiting on the owner's answer, in
    /// timeline order: questions, approvals, and credential requests.
    fn waiting_question_rows(&self, cx: &App) -> Vec<usize> {
        let Some(view) = self.shown(cx) else {
            return Vec::new();
        };
        let Some(conversation) = view.conversation.as_ref() else {
            return Vec::new();
        };
        view.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| match row.key {
                RowKey::Card(CardKey::Question(id)) => {
                    conversation.question(id).is_some_and(Question::is_pending)
                        && !view.cards.submit(id).is_some_and(QuestionForm::locks)
                }
                RowKey::Card(CardKey::SecretRequest(id)) => {
                    conversation
                        .secret_request(id)
                        .is_some_and(|request| request.is_pending())
                        && !view
                            .cards
                            .secrets
                            .get(&id)
                            .is_some_and(|card| card.request.busy())
                }
                _ => false,
            })
            .map(|(ix, _)| ix)
            .collect()
    }

    fn jump_to_question(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.waiting_question_rows(cx).first().copied() else {
            return;
        };
        self.update_view(cx, |view, cx| {
            view.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            });
            let reveal =
                super::conversation::Reveal::new(view.rows[ix].key, super::conversation::Spot::Row);
            view.start_reveal(reveal, cx);
        });
    }

    /// The strip above the composer while the bot waits on the owner. It
    /// shows only while no waiting card is on screen, so the card itself is
    /// the one signal when the owner can see it.
    pub(super) fn render_question_bar(
        &self,
        bot_name: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = self.waiting_question_rows(cx);
        let view = self.shown(cx)?;
        let mut sightings = view.sightings.0.borrow_mut();
        let viewport = view.list.viewport_bounds();
        let hidden = rows.iter().any(|ix| {
            sightings
                .painted
                .get(&view.rows[*ix].key)
                .is_some_and(|bounds| shows(*bounds, viewport))
        });
        sightings.hidden = hidden;
        drop(sightings);
        if hidden {
            return None;
        }
        let waiting = rows.len();
        let first = *rows.first()?;
        let secret = matches!(
            view.rows[first].key,
            RowKey::Card(CardKey::SecretRequest(_))
        );
        let theme = cx.theme();
        Some(
            h_flex()
                .w_full()
                .min_w_0()
                .gap_3()
                .items_center()
                .px_3()
                .py_1p5()
                .rounded(theme.radius)
                .bg(theme.warning.opacity(0.12))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.warning)
                        .child(Icon::new(IconName::Pause).small()),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1p5()
                        .text_sm()
                        .child(
                            div()
                                .flex_none()
                                .font_semibold()
                                .child(format!("{bot_name} is paused")),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(if waiting == 1 {
                                    "· waiting on your answer".to_owned()
                                } else {
                                    format!("· waiting on {waiting} answers")
                                }),
                        ),
                )
                .child(
                    Button::new("jump-to-question")
                        .control(Tier::Ghost, Scale::Compact, false, cx)
                        .icon(IconName::ArrowDown)
                        .label(if secret {
                            "Jump to request"
                        } else {
                            "Jump to question"
                        })
                        .on_click(cx.listener(|app, _, _, cx| app.jump_to_question(cx))),
                )
                .into_any_element(),
        )
    }
}

/// How much of a waiting card must show before the paused strip steps aside.
const VISIBLE_ENOUGH: f32 = 48.;

/// Where each card that can pause the bot was painted in the latest frame,
/// and whether the paused strip stepped aside for one of them. The list
/// paints only rows near the viewport, so a card missing here is off screen.
#[derive(Clone, Default)]
pub(super) struct Sightings(std::rc::Rc<std::cell::RefCell<Painted>>);

#[derive(Default)]
struct Painted {
    painted: std::collections::HashMap<RowKey, Bounds<Pixels>>,
    hidden: bool,
}

impl Sightings {
    /// Forgets where cards were painted, before the transcript paints anew.
    /// A cached transcript keeps its last paint, and with it these bounds.
    pub(super) fn clear(&self) {
        self.0.borrow_mut().painted.clear();
    }
}

/// Whether enough of a card shows inside the conversation viewport to act on.
fn shows(card: Bounds<Pixels>, viewport: Bounds<Pixels>) -> bool {
    let shown = card.bottom().min(viewport.bottom()) - card.top().max(viewport.top());
    shown >= px(VISIBLE_ENOUGH).min(card.size.height)
}

impl ConversationView {
    /// Records where a pausing card was painted. When that flips whether
    /// the paused strip should show, the app renders again to follow it.
    pub(super) fn sighted(&self, key: RowKey, card: AnyElement) -> AnyElement {
        let sightings = self.sightings.clone();
        let list = self.list.clone();
        let owner = self.app.clone();
        div()
            .w_full()
            .child(card)
            .on_prepaint(move |bounds, window, cx| {
                sightings.0.borrow_mut().painted.insert(key, bounds);
                window.defer(cx, move |_, cx| {
                    let viewport = list.viewport_bounds();
                    let state = sightings.0.borrow();
                    let any = state
                        .painted
                        .values()
                        .any(|bounds| shows(*bounds, viewport));
                    // Showing a card hides the strip; losing the last one
                    // brings it back. Settled cards never set `hidden`.
                    if any != state.hidden {
                        drop(state);
                        let _ = owner.update(cx, |_, cx| cx.notify());
                    }
                });
            })
            .into_any_element()
    }
}

/// The rounded, tinted square that leads every card header.
fn tile(icon: IconName, color: Hsla) -> Div {
    h_flex()
        .size_9()
        .flex_none()
        .justify_center()
        .rounded(px(9.))
        .bg(color.opacity(0.16))
        .text_color(color)
        .child(Icon::new(icon).size_4())
}

/// A status pill in the task card's style, with working dots while busy.
fn pill(id: Uuid, label: &'static str, color: Hsla, working: bool) -> Div {
    h_flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(color.opacity(0.3))
        .bg(color.opacity(0.08))
        .text_xs()
        .text_color(color)
        .child(label)
        .when(working, |pill| {
            pill.child(super::view::working_dots(id, color))
        })
}

/// The one-line summary a settled card folds into; clicking it shows the
/// card's context.
fn receipt(
    id: Uuid,
    done: bool,
    title: String,
    outcome: String,
    expanded: bool,
    theme: &Theme,
) -> Button {
    Button::new(SharedString::from(format!("question-receipt-{id}")))
        .focus_ring(false)
        .ghost()
        .small()
        .w_full()
        .h_auto()
        .px_4()
        .py_3()
        .rounded(theme.radius_lg)
        .cursor_pointer()
        .accessibility_label(format!("{title} {outcome}"))
        .child(
            h_flex()
                .w_full()
                .gap_3()
                .child(
                    Icon::new(if done {
                        IconName::Check
                    } else {
                        IconName::CircleOff
                    })
                    .size_4()
                    .text_color(if done {
                        theme.success
                    } else {
                        theme.muted_foreground
                    }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .text_left()
                                .whitespace_normal()
                                .when(!done, |title| title.text_color(theme.muted_foreground))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_left()
                                .whitespace_normal()
                                .text_color(theme.muted_foreground)
                                .child(outcome),
                        ),
                )
                .child(
                    Icon::new(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size_3()
                    .text_color(theme.muted_foreground),
                ),
        )
}

/// A red callout for an error the owner can act on.
fn callout(text: String, theme: &Theme) -> Div {
    super::action_card::failure(theme, text)
}

#[cfg(test)]
mod tests {
    use super::{letter, outcome, shows};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_paused_strip_steps_aside_only_while_enough_of_a_card_shows() {
        let viewport = Bounds::new(point(px(0.), px(100.)), size(px(700.), px(400.)));
        let card =
            |top: f32, height: f32| Bounds::new(point(px(0.), px(top)), size(px(700.), px(height)));
        assert!(shows(card(200., 200.), viewport));
        assert!(
            shows(card(450., 200.), viewport),
            "50 px peek above the composer"
        );
        assert!(
            !shows(card(470., 200.), viewport),
            "30 px peek is not enough"
        );
        assert!(!shows(card(-150., 200.), viewport), "scrolled away above");
        assert!(!shows(card(520., 200.), viewport), "below the viewport");
        assert!(
            shows(card(300., 30.), viewport),
            "a short card counts when whole"
        );
    }
    use crate::model::{APPROVE, DENY};
    use else_wire::questions::{Question, QuestionAnswer, QuestionChoice, QuestionUse};
    use else_wire::questions::{QuestionKind, QuestionStatus};
    use uuid::Uuid;

    fn question(kind: QuestionKind, status: QuestionStatus, answer: Option<&str>) -> Question {
        let choices = if kind == QuestionKind::Choice {
            vec![
                QuestionChoice {
                    id: "a".into(),
                    label: "Plain text".into(),
                },
                QuestionChoice {
                    id: "b".into(),
                    label: "HTML digest".into(),
                },
            ]
        } else {
            vec![
                QuestionChoice {
                    id: APPROVE.into(),
                    label: "Approve once".into(),
                },
                QuestionChoice {
                    id: DENY.into(),
                    label: "Deny".into(),
                },
            ]
        };
        Question {
            bot_id: None,
            turn_id: None,
            created_at: None,
            id: Uuid::nil(),
            kind,
            title: "t".into(),
            action: None,
            context: None,
            choices,
            multiple: false,
            status,
            answer: answer.map(|id| QuestionAnswer::Single(id.to_owned())),
            settled_at: None,
            used: None,
        }
    }

    #[test]
    fn settled_cards_say_what_happened_and_grant_nothing_when_skipped() {
        assert_eq!(
            outcome(
                &question(QuestionKind::Choice, QuestionStatus::Answered, Some("b")),
                "Mail"
            ),
            "You chose HTML digest."
        );
        assert_eq!(
            outcome(
                &question(QuestionKind::External, QuestionStatus::Answered, Some(DENY)),
                "Mail"
            ),
            "Denied."
        );
        assert!(
            outcome(
                &question(QuestionKind::Destructive, QuestionStatus::Skipped, None),
                "Mail"
            )
            .contains("Nothing was approved")
        );
        assert!(
            outcome(
                &question(QuestionKind::Choice, QuestionStatus::Cancelled, None),
                "Mail"
            )
            .starts_with("Withdrawn")
        );
        assert_eq!(
            outcome(
                &question(QuestionKind::Choice, QuestionStatus::Pending, None),
                "Mail"
            ),
            ""
        );
        assert_eq!(letter("c"), "C");
    }

    #[test]
    fn an_approval_says_whether_its_call_ran() {
        let mut card = question(
            QuestionKind::External,
            QuestionStatus::Answered,
            Some(APPROVE),
        );
        assert_eq!(outcome(&card, "Mail"), "Approved once.");
        let at = "2026-11-13T07:14:47Z".parse().unwrap();
        let stamp = super::super::message_row::stamp(at);
        for (used, said) in [
            (
                QuestionUse::Completed { at },
                format!("Approved once. Ran at {stamp}."),
            ),
            (
                QuestionUse::Error { at },
                format!("Approved once. Tried at {stamp}; it returned an error."),
            ),
            (
                QuestionUse::Started { at },
                format!("Approved once. Started at {stamp}; no result recorded yet."),
            ),
        ] {
            card.used = Some(used);
            assert_eq!(outcome(&card, "Mail"), said);
        }
    }

    #[test]
    fn task_approval_names_the_saved_category_and_target() {
        let mut card = question(
            QuestionKind::Destructive,
            QuestionStatus::Answered,
            Some(crate::model::APPROVE_TASK),
        );
        for action in [
            serde_json::json!({ "host": "ssh omarchy-m1 tailscale status", "task_scope": {
                "task": "Manage Tailscale", "target": "SSH host omarchy-m1"
            }}),
            serde_json::json!({ "permission": { "scope": "task", "kind": "destructive",
                "task": "Manage Tailscale", "target": "SSH host omarchy-m1"
            }}),
        ] {
            card.action = Some(serde_json::from_value(action).unwrap());
            assert_eq!(
                outcome(&card, "Tech Manager"),
                "Always allowed for this bot: Manage Tailscale on SSH host omarchy-m1."
            );
        }
    }

    #[test]
    fn tool_approval_keeps_its_scope_visible_without_context() {
        let mut card = question(
            QuestionKind::External,
            QuestionStatus::Answered,
            Some(crate::model::APPROVE_TOOL),
        );
        for action in [
            serde_json::json!({"tool": "mcp_request", "args": {
                "id": "tickets", "method": "tools/call", "tool": "create_ticket", "effect": "external"
            }}),
            serde_json::json!({"permission": {
                "scope": "mcp_tool", "mcp_id": "tickets", "tool": "create_ticket", "kind": "external"
            }}),
        ] {
            card.action = Some(serde_json::from_value(action).unwrap());
            assert_eq!(card.mcp_tool_scope(), Some(("tickets", "create_ticket")));
            assert_eq!(
                outcome(&card, "Tracker"),
                "Always allowed for this bot: tickets · create_ticket for this action type."
            );
        }
    }

    #[test]
    fn rule_approval_names_both_bots_and_its_standing_scope() {
        let mut card = question(
            QuestionKind::External,
            QuestionStatus::Answered,
            Some(crate::model::APPROVE_RULES),
        );
        card.action = Some(
            serde_json::from_value(serde_json::json!({
                "rule_update": {
                    "bot_id": Uuid::nil(),
                    "bot_name": "Scout",
                    "from_bot_id": Uuid::from_u128(2),
                    "from_bot_name": "Main",
                    "section": "DM cap",
                    "content": "Do: at most 3 per run.",
                    "change": "added",
                    "diff": [
                        { "op": "add", "text": "## DM cap" },
                        { "op": "add", "text": "Do: at most 3 per run." }
                    ],
                    "relayed_words": "Owner said cap DMs at 3 per run."
                }
            }))
            .unwrap(),
        );
        assert_eq!(card.rule_update().unwrap().from_bot_name, "Main");
        assert_eq!(
            outcome(&card, "Scout"),
            "Approved, and rule changes passed on by Main are always allowed for Scout."
        );
    }
}

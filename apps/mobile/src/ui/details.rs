//! A bot's details, as the desktop's right panel shows them: its avatar
//! and name, its model, rules, routines, reminders, what it is watching,
//! and what wakes it. The lists come from the open chat, so they follow
//! the bot's live updates.

use chrono::{DateTime, Local, Utc};
use else_client::request::Request;
use else_native::screens::details;
use else_wire::bots::Bot;
use else_wire::conversation::BotExtras;
use else_wire::routines::Routine;
use nsh_base::{alert_dialog, nav_page};
use nsh_core::element::header::HeaderItem;
use nsh_core::prelude::*;
use uuid::Uuid;

use super::list;
use super::parts::{self, colors};
use super::session::{self, Chat};

fn key(bot: Uuid) -> String {
    format!("details-{bot}")
}

pub fn open(bot: Uuid, chat: Signal<Chat>) {
    super::push(key(bot), move || screen(bot, chat));
}

/// The open chat's lists, as far as the chat has loaded.
#[derive(Clone, PartialEq)]
enum Lists {
    Loading,
    Failed(String),
    /// `stale` while the chat fetches a newer page after a gap.
    Ready {
        extras: BotExtras,
        stale: bool,
    },
}

fn screen(bot: Uuid, chat: Signal<Chat>) -> NavPage {
    let lists = computed(move || {
        chat.with(|c| match c {
            Chat::Loading => Lists::Loading,
            Chat::Failed(message) => Lists::Failed(message.clone()),
            Chat::Ready(conversation) => Lists::Ready {
                extras: conversation.extras().as_ref().clone(),
                stale: false,
            },
            Chat::Recovering(conversation) => Lists::Ready {
                extras: conversation.extras().as_ref().clone(),
                stale: true,
            },
        })
    });
    // Reconnecting reads again. The first read does not wait for the
    // socket: a proxy may serve HTTP while it blocks WebSockets.
    let reachable = computed(move || {
        !matches!(
            session::live_state().get(),
            session::LiveState::Offline(_) | session::LiveState::Unauthorized
        )
    });
    // Back on top of the stack (from the Model or Rules screen, or after
    // another device changed something), the model and rules are read
    // again: an owner's change on another device sends no live event.
    let on_top = computed(move || {
        super::routes().with(|r| r.0.last().is_some_and(|route| *route.key == *key(bot)))
    });
    // The model is read again after each bot.updated: the bot may have
    // changed its own model.
    let updates = computed(move || chat.with(|c| c.conversation().map_or(0, |c| c.bot_updates())));
    let model = resource(
        move || on_top.get().then(|| (updates.get(), reachable.get())),
        move |_, _| super::model::load_profile(session::server().client.clone(), bot),
    );
    // The rules are read again whenever the bot saves a new version, also
    // while the Rules page shows them.
    let version = computed(move || match lists.get() {
        Lists::Ready { extras, .. } => extras.rules_version,
        Lists::Loading | Lists::Failed(_) => None,
    });
    let rules = resource(
        move || Some((version.get(), on_top.get(), reachable.get())),
        move |_, _| {
            let client = session::server().client.clone();
            async move { client.rules(bot).await.map_err(|err| err.to_string()) }
        },
    );

    let bot_record =
        computed(move || session::bots().with(|b| b.list.iter().find(|x| x.id == bot).cloned()));
    let header = view()
        .items_center()
        .gap_2()
        .pb_2()
        .child(parts::avatar(
            move || bot_record.with(|b| b.as_ref().map(|b| b.avatar).unwrap_or_default()),
            96.0,
        ))
        .child(
            text(move || {
                bot_record.with(|b| b.as_ref().map(|b| b.name.clone()).unwrap_or_default())
            })
            .text_size(px(22.0))
            .font_weight(FontWeight::BOLD)
            .text_color(colors::label()),
        );

    // The Model screen loads and retries on its own, so the row always
    // opens it, even while this screen's read is failing.
    let model_row = dynamic(move || {
        let detail = model.with(|info| details::model_detail(info, model.error().is_some()));
        Some(list::link_row(
            "Model",
            detail,
            Some(move || super::model::open(bot)),
        ))
    });

    let rules_row = dynamic(move || {
        let (detail, any) = rules.with(|file| details::rules_detail(file, rules.error().is_some()));
        Some(list::link_row(
            "Rules",
            detail,
            any.then_some(move || super::rules::open(bot, rules)),
        ))
    });

    let lists = dynamic(move || {
        Some(match lists.get() {
            Lists::Loading => parts::footnote("Loading…").into_element(),
            Lists::Failed(message) => parts::footnote(message).into_element(),
            Lists::Ready { extras, stale } => {
                let now = Utc::now();
                view()
                    .gap_6()
                    .child(stale.then(|| parts::footnote("Updating…")))
                    .child(routines(&extras, bot, chat))
                    .child(reminders(&extras, bot, chat))
                    .child(watching(&extras, now, bot))
                    .child(triggers(&extras, bot))
                    .into_element()
            }
        })
    });

    let edit_item = move || {
        bot_record
            .get()
            .map(|record| {
                vec![
                    HeaderItem::new("Edit")
                        .key("edit")
                        .on_press(move || super::edit_bot::open(record.clone())),
                ]
            })
            .unwrap_or_default()
    };
    nav_page()
        .key(key(bot))
        .title("Details")
        .header_large_title(false)
        .header_right_items(edit_item)
        .child(
            scroll().flex_1().bg(colors::background()).child(
                view()
                    .py_6()
                    .gap_6()
                    .child(header)
                    .child(
                        view()
                            .child(list::card([
                                model_row.into_element(),
                                rules_row.into_element(),
                            ]))
                            .child(parts::footnote(details::RULES_NOTE)),
                    )
                    .child(mute_section(bot, bot_record))
                    .child(lists)
                    .child(delete_section(bot, bot_record)),
            ),
        )
}

/// The bot's category, opening the picker.
fn category_row(bot: Uuid) -> impl IntoElement {
    dynamic(move || {
        let name = session::bots().with(|b| details::category_name(b, bot));
        Some(list::link_row(
            "Category",
            name,
            Some(move || super::categories::open_picker(bot)),
        ))
    })
}

/// Mute: a muted bot is unread and announced only while it waits on the
/// owner. The switch shows what the server saved.
fn mute_section(bot: Uuid, record: Memo<Option<Bot>>) -> View {
    let request = signal(Request::<bool>::Idle);
    let muted = move || record.with(|b| b.as_ref().is_some_and(|b| b.muted));
    let set = move |on: bool| {
        let client = session::server().client.clone();
        session::submit(
            request,
            on,
            move |on| client.set_muted(bot, on),
            move |saved| {
                session::update_bot(saved);
                request.try_set(Request::Idle);
            },
        );
    };
    view()
        .child(list::card([
            category_row(bot).into_element(),
            list::switch_row("Mute", muted, move || !request.with(Request::busy), set),
        ]))
        .child(parts::footnote(move || {
            request
                .with(|r| r.error().map(str::to_owned))
                .unwrap_or_else(|| details::MUTE_NOTE.to_owned())
        }))
}

/// Deleting the bot, after a confirmation: its work stops and it leaves
/// the list; its history, memory and files are kept. The server's main
/// bot cannot be deleted.
fn delete_section(bot: Uuid, record: Memo<Option<Bot>>) -> impl IntoElement {
    let request = signal(Request::<()>::Idle);
    let main = computed(move || session::bots().with(|b| b.default_bot_id == Some(bot)));
    let delete = move || {
        let name = record.with_untracked(|b| b.as_ref().map(|b| b.name.clone()));
        let Some(name) = name else { return };
        session::spawn_held(async move {
            let choice = alert_dialog()
                .title(format!("Delete {name}?"))
                .description(details::DELETE_BOT)
                .cancel("cancel", "Cancel")
                .destructive("delete", "Delete")
                .show()
                .await;
            if !matches!(choice, Ok(r) if r.action.as_deref() == Some("delete")) {
                return;
            }
            let client = session::server().client.clone();
            session::submit(
                request,
                (),
                move |()| client.delete_bot(bot),
                move |_| {
                    // Its chat and the screens over it close with it.
                    session::close_bot_screens(bot);
                    session::refresh_bots();
                },
            );
        });
    };
    when(
        move || !main.get(),
        move || {
            view()
                .child(list::card([list::action_row(
                    "Delete Bot",
                    true,
                    move || !request.with(Request::busy),
                    delete,
                )]))
                .child(dynamic(move || {
                    request
                        .with(|r| r.error().map(str::to_owned))
                        .map(parts::footnote)
                }))
        },
    )
}

/// One list of the screen: its title, then its rows or what to ask the
/// bot when it is empty.
fn list(title: &'static str, empty: &'static str, rows: Vec<View>) -> View {
    let rows: Vec<AnyElement> = if rows.is_empty() {
        vec![
            text(empty)
                .p_4()
                .text_size(px(15.0))
                .line_height(px(20.0))
                .text_color(colors::secondary())
                .into_element(),
        ]
    } else {
        rows.into_iter().map(IntoElement::into_element).collect()
    };
    list::section(Some(title), rows, None)
}

/// An item of a list: a title, then detail lines, a warning one in orange.
fn item(title: String, lines: Vec<String>, warning: Option<String>, body: Option<String>) -> View {
    view().px_4().py(px(11.0)).gap(px(2.0)).child(
        view()
            .gap(px(2.0))
            .child(text(title).text_size(px(17.0)).text_color(colors::label()))
            .children(lines.into_iter().map(|line| {
                text(line)
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .text_color(colors::secondary())
            }))
            .child(warning.map(|line| {
                text(line)
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .text_color(colors::warning())
            }))
            .child(body.map(|body| {
                text(body)
                    .number_of_lines(3)
                    .text_size(px(15.0))
                    .line_height(px(20.0))
                    .text_color(colors::secondary())
            })),
    )
}

/// An item with its lines.
fn lines_item(title: String, lines: details::Lines) -> View {
    item(title, lines.lines, lines.warning, lines.body)
}

/// A list item that opens the owner's actions on it.
fn pressable(item: View, on_press: impl Fn() + 'static) -> View {
    item.active(|s| s.bg(colors::fill()))
        .role(AccessibilityRole::Button)
        .on_press(on_press)
}

/// A routine's or reminder's row, opening its controls.
fn routine_row(routine: &Routine, bot: Uuid, chat: Signal<Chat>) -> View {
    let id = routine.id;
    pressable(
        lines_item(routine.name.clone(), details::routine_lines(routine)),
        move || super::routine::open(bot, id, chat),
    )
}

fn routines(extras: &BotExtras, bot: Uuid, chat: Signal<Chat>) -> View {
    let rows = details::routines(extras)
        .into_iter()
        .map(|r| routine_row(r, bot, chat))
        .collect();
    list("Routines", details::ROUTINES_EMPTY, rows)
}

fn reminders(extras: &BotExtras, bot: Uuid, chat: Signal<Chat>) -> View {
    let rows = details::reminders(extras)
        .into_iter()
        .map(|r| routine_row(r, bot, chat))
        .collect();
    list("Reminders", details::REMINDERS_EMPTY, rows)
}

fn watching(extras: &BotExtras, now: DateTime<Utc>, bot: Uuid) -> View {
    let today = Local::now().date_naive();
    let rows = details::watchers(extras)
        .map(|watcher| {
            let lines = details::watcher_lines(watcher, now, today);
            let (id, purpose) = (watcher.id, watcher.purpose.clone());
            pressable(
                item(watcher.purpose.clone(), lines, None, None),
                move || super::automation::watcher(bot, id, purpose.clone()),
            )
        })
        .collect();
    list("Watching", details::WATCHING_EMPTY, rows)
}

fn triggers(extras: &BotExtras, bot: Uuid) -> View {
    let mail = extras.mail_triggers.iter().map(|t| {
        let trigger = t.clone();
        pressable(
            lines_item(t.address.clone(), details::mail_lines(t)),
            move || super::automation::mail(bot, trigger.clone()),
        )
    });
    let social = extras.social_triggers.iter().map(|t| {
        let trigger = t.clone();
        pressable(
            lines_item(t.title().to_owned(), details::social_lines(t)),
            move || super::automation::social(bot, trigger.clone()),
        )
    });
    let webhooks = extras.webhooks.iter().map(|w| {
        let hook = w.clone();
        pressable(
            lines_item(w.name.clone(), details::webhook_lines(w)),
            move || super::automation::webhook(bot, hook.clone()),
        )
    });
    list(
        "Triggers",
        details::TRIGGERS_EMPTY,
        mail.chain(social).chain(webhooks).collect(),
    )
}

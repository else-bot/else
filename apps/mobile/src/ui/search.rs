//! Searching one bot's chat: the server's matches, newest first, each with
//! who wrote it and its text; a tap shows the message among its neighbours,
//! as iOS Messages shows a search result in context.

use else_native::screens::search::{Results, around, find, in_context, shown};
use else_wire::conversation::SearchHit;
use else_wire::items::{Item, ItemKind};
use nsh_base::{input, nav_page};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::list;
use super::parts::{self, colors};
use super::session;

pub fn open(bot: Uuid) {
    super::push(format!("search-{bot}"), move || screen(bot));
}

fn screen(bot: Uuid) -> NavPage {
    let query = signal(String::new());
    let results = signal(Results::Idle);
    // Each search supersedes the one before: only the newest lands.
    let round = signal(0_u64);
    let search = move || {
        let wanted = query.get_untracked().trim().to_owned();
        // A new search, even an empty one, makes any earlier one stale.
        let this = round.get_untracked() + 1;
        round.set(this);
        if wanted.is_empty() {
            results.set(Results::Idle);
            return;
        }
        results.set(Results::Searching);
        let client = session::server().client.clone();
        spawn(async move {
            let outcome = find(client, bot, wanted).await;
            if round.try_get() == Some(this) {
                results.try_set(outcome);
            }
        });
    };
    let body = dynamic(move || {
        let results = results.get();
        if let Some(note) = results.note() {
            return Some(parts::footnote(note).into_element());
        }
        let header = results.header();
        let footer = results.footer();
        Some(match results {
            Results::Found { found, .. } => {
                let rows: Vec<AnyElement> = found
                    .into_iter()
                    .map(|found| {
                        let (title, snippet) = found.title_and_snippet();
                        let hit = found.hit;
                        view()
                            .px_4()
                            .py(px(11.0))
                            .gap(px(2.0))
                            .active(|s| s.bg(colors::fill()))
                            .role(AccessibilityRole::Button)
                            .on_press(move || open_context(bot, hit))
                            .child(
                                text(title)
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors::secondary()),
                            )
                            .child(
                                text(snippet)
                                    .number_of_lines(3)
                                    .text_size(px(15.0))
                                    .line_height(px(20.0))
                                    .text_color(colors::label()),
                            )
                            .into_element()
                    })
                    .collect();
                list::section(header, rows, footer).into_element()
            }
            _ => return None,
        })
    });
    nav_page()
        .key(format!("search-{bot}"))
        .title("Search")
        .header_large_title(false)
        .child(
            scroll()
                .flex_1()
                .bg(colors::background())
                .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
                .child(
                    view()
                        .py_4()
                        .gap_4()
                        .child(
                            parts::group().child(
                                input()
                                    .px_4()
                                    .min_h(px(44.0))
                                    .value(query)
                                    .on_change(move |t: &str| query.set(t.to_owned()))
                                    .placeholder("Search")
                                    .auto_focus(true)
                                    .auto_capitalize(AutoCapitalize::None)
                                    .return_key_type(ReturnKeyType::Search)
                                    .on_submit(move |_: &str| search())
                                    .text_size(px(17.0))
                                    .text_color(colors::label())
                                    .placeholder_color(|| color(colors::secondary()))
                                    .caret_color(|| color(colors::tint()))
                                    .label("Search this chat"),
                            ),
                        )
                        .child(body),
                ),
        )
}

fn open_context(bot: Uuid, hit: SearchHit) {
    super::push(format!("search-{bot}-{}", hit.item_id), move || {
        context(bot, hit)
    });
}

/// The match among its neighbours, the match marked.
fn context(bot: Uuid, hit: SearchHit) -> NavPage {
    let around = resource(
        || Some(()),
        move |(), _| {
            let client = session::server().client.clone();
            async move { around(client, bot, hit).await }
        },
    );
    let body = dynamic(move || match (around.get(), around.error()) {
        (None, None) => Some(
            view()
                .py_4()
                .child(parts::footnote("Loading…"))
                .into_element(),
        ),
        (None, Some(message)) => Some(view().py_4().child(parts::footnote(message)).into_element()),
        (Some(items), _) => {
            let (items, at) = match in_context(items, hit.item_id) {
                Ok(found) => found,
                Err(message) => {
                    return Some(view().py_4().child(parts::footnote(message)).into_element());
                }
            };
            let count = items.len();
            let items = std::rc::Rc::new(items);
            Some(untracked(|| {
                virtual_list(
                    move || count,
                    move |row: Position| {
                        let item = &items[row.index()];
                        view().py_1().child(message(item, item.id == hit.item_id))
                    },
                )
                .estimated_item_size(px(80.0))
                .initial_scroll_index(at)
                .flex_1()
                .content_padding_top(px(12.0))
                .content_padding_bottom(px(12.0))
                .into_element()
            }))
        }
    });
    nav_page()
        .key(format!("search-{bot}-{}", hit.item_id))
        .title("Match")
        .header_large_title(false)
        .child(view().flex_1().bg(colors::chat()).child(body))
}

/// One message of the context: the owner's on the right, the rest on the
/// left, the match ringed.
fn message(item: &Item, matched: bool) -> impl IntoElement {
    let owner = item.kind == ItemKind::User;
    let row = view().px_4().w_full();
    if owner {
        row.items_end()
    } else {
        row.items_start()
    }
    .child(
        view()
            .max_w(relative(0.85))
            .px(px(14.0))
            .py(px(8.0))
            .rounded(px(18.0))
            .border_curve(BorderCurve::Continuous)
            .bg(if owner {
                colors::bubble_owner()
            } else {
                colors::bubble_bot()
            })
            .border_2()
            .border_color(if matched {
                colors::warning()
            } else if owner {
                colors::bubble_owner()
            } else {
                colors::bubble_bot()
            })
            .child(
                text(shown(&item.text).to_owned())
                    .selectable(true)
                    .text_size(px(16.0))
                    .line_height(px(21.0))
                    .text_color(if owner {
                        rgb(0xffffff).into()
                    } else {
                        colors::label()
                    }),
            ),
    )
}

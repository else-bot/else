use super::ElseApp;
use super::conversation::on_app;
use super::task_reply::state::format_elapsed;
use crate::avatar::bot_avatar;
use crate::controls::{Control as _, Scale, Tier};
use crate::model::Wait;
use chrono::{DateTime, Utc};
use else_wire::delegations::{Delegation, DelegationStatus};
use else_wire::waits::{ComputerJobWait, McpWait};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use uuid::Uuid;

/// How one bot's waiting tray is open, kept while the bot is listed.
pub(super) struct Tray {
    /// It lists its waits instead of only its header.
    expanded: bool,
    /// Waits whose details are open.
    open: HashSet<Uuid>,
    /// Waits whose last raw status result is shown.
    raw: HashSet<Uuid>,
    /// Waits the owner asked to stop that the server has not settled yet.
    stopping: HashSet<Uuid>,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            expanded: true,
            open: HashSet::new(),
            raw: HashSet::new(),
            stopping: HashSet::new(),
        }
    }
}

/// About three rows; more scroll inside the tray so the composer stays put.
const MAX_ROWS_HEIGHT: f32 = 240.;
/// Characters of a job's last result shown in its details.
const SHOWN_RESULT: usize = 600;
/// Characters of an unreadable check's first line shown in its details.
const SHOWN_LINE: usize = 160;

/// The first non-empty line of a task's latest message, as plain text.
fn first_line(text: &str) -> Option<String> {
    else_plain_text::lines(text).into_iter().next()
}

/// The first web link in `text`, such as a PR or thread URL in a status.
fn first_link(text: &str) -> Option<String> {
    let start = text.find("https://").or_else(|| text.find("http://"))?;
    let link: String = text[start..]
        .chars()
        .take_while(|c| {
            !c.is_whitespace()
                && !matches!(c, '"' | '\'' | '\\' | '<' | '>' | ')' | ']' | '}' | ',')
        })
        .collect();
    let link = link.trim_end_matches(['.', ';', ':']);
    (link.len() > "https://".len()).then(|| link.to_owned())
}

fn elapsed_since(at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<String> {
    at.map(|at| format_elapsed((now - at).num_seconds().max(0)))
}

impl ElseApp {
    fn tray(&self, bot: Uuid) -> Option<&Tray> {
        self.trays.get(&bot)
    }

    pub(super) fn toggle_waiting_tray(&mut self, bot: Uuid, cx: &mut Context<Self>) {
        let tray = self.trays.entry(bot).or_default();
        tray.expanded = !tray.expanded;
        cx.notify();
    }

    fn toggle_wait(&mut self, bot: Uuid, wait: Uuid, cx: &mut Context<Self>) {
        let open = &mut self.trays.entry(bot).or_default().open;
        if !open.remove(&wait) {
            open.insert(wait);
        }
        cx.notify();
    }

    fn toggle_raw(&mut self, bot: Uuid, wait: Uuid, cx: &mut Context<Self>) {
        let raw = &mut self.trays.entry(bot).or_default().raw;
        if !raw.remove(&wait) {
            raw.insert(wait);
        }
        cx.notify();
    }

    /// Stop one wait. The turn update that settles it arrives on the stream.
    fn stop_wait(&mut self, bot: Uuid, wait: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows(bot, cx) || !self.trays.entry(bot).or_default().stopping.insert(wait) {
            return;
        }
        cx.notify();
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = client.cancel_wait(bot, wait).await;
            let _ = this.update(cx, |app, cx| {
                if let Some(tray) = app.trays.get_mut(&bot) {
                    tray.stopping.remove(&wait);
                }
                match result {
                    Ok(()) => {}
                    Err(err) if app.unauthorized(&err, cx) => {}
                    // It ended first; the stream shows how.
                    Err(err) if err.code() == Some("wait_ended") => {}
                    Err(err) => app.notice = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What this bot waits on, docked above the composer: one row per job
    /// or task, each stoppable on its own.
    pub(super) fn render_waiting_tray(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // The rows borrow the shown conversation, so their handlers reach
        // this window through a handle instead of `cx.listener`.
        let this = cx.entity().downgrade();
        let cx: &App = cx;
        let view = self.shown(cx)?;
        let waits = view.conversation.as_ref()?.waiting_on();
        if waits.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let sender = self.bots.iter().find(|bot| bot.id == view.bot_id);
        let sender_name = sender.map_or_else(|| "This bot".to_owned(), |b| b.name.clone());
        let bot = view.bot_id;
        let collapsed = self.tray(bot).is_some_and(|tray| !tray.expanded);
        let summary = format!("{sender_name} is waiting on {}", Wait::summary(&waits));
        let tasks = waits.iter().filter_map(|wait| match wait {
            Wait::Task(task) => Some(task.target_bot_id),
            _ => None,
        });

        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .px_2()
            .pb_1p5()
            .text_xs()
            .text_color(theme.muted_foreground)
            .when(!collapsed, |row| {
                row.border_b_1().border_color(theme.border.opacity(0.6))
            })
            .children(super::view::face_stack(
                &self.bots,
                "tray-stack",
                tasks,
                px(16.),
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(summary),
            )
            .when(!collapsed, |row| {
                row.child(div().flex_none().child("· continues as each one lands"))
            })
            .child(div().flex_1())
            .child(
                Button::new("waiting-tray-toggle")
                    .control(Tier::Ghost, Scale::Compact, false, cx)
                    .label(if collapsed { "Show" } else { "Hide" })
                    .accessibility_label(if collapsed {
                        "Show what this bot is waiting on"
                    } else {
                        "Hide what this bot is waiting on"
                    })
                    .on_click(on_app(&this, move |app, _, _, cx| {
                        app.toggle_waiting_tray(bot, cx)
                    })),
            );

        let rows = (!collapsed).then(|| {
            waits
                .iter()
                .enumerate()
                .map(|(ix, wait)| {
                    let row = match wait {
                        Wait::Task(task) => self.render_task_row(task, &sender_name, &this, cx),
                        _ => self.render_job_row(bot, wait, &this, cx),
                    };
                    div()
                        .w_full()
                        .when(ix > 0, |row| {
                            row.border_t_1().border_color(theme.border.opacity(0.4))
                        })
                        .child(row)
                })
                .collect::<Vec<_>>()
        });

        Some(
            v_flex()
                .id("waiting-tray")
                .w_full()
                .pt_1p5()
                .px_1()
                .pb_1()
                .rounded(theme.radius_lg)
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .bg(theme.sidebar.opacity(0.6))
                .child(header)
                .when_some(rows, |tray, rows| {
                    tray.child(
                        v_flex()
                            .id("waiting-tray-rows")
                            .w_full()
                            .max_h(px(MAX_ROWS_HEIGHT))
                            .overflow_y_scroll()
                            .children(rows),
                    )
                })
                .into_any_element(),
        )
    }

    fn stop_button(
        &self,
        wait: &Wait<'_>,
        label: &str,
        this: &WeakEntity<Self>,
        cx: &App,
    ) -> Option<Button> {
        let view = self.shown(cx)?;
        if !wait.stoppable() {
            return None;
        }
        let (bot, id) = (view.bot_id, wait.id());
        let stopping = self
            .tray(bot)
            .is_some_and(|tray| tray.stopping.contains(&id));
        Some(
            Button::new(SharedString::from(format!("tray-stop-{id}")))
                .control(Tier::Ghost, Scale::Compact, stopping, cx)
                .label(if stopping { "Stopping…" } else { "Stop" })
                .accessibility_label(format!("Stop {label}"))
                .on_click(on_app(this, move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.stop_wait(bot, id, window, cx);
                })),
        )
    }

    fn render_job_row(
        &self,
        bot: Uuid,
        wait: &Wait<'_>,
        this: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let id = wait.id();
        let expanded = self.tray(bot).is_some_and(|tray| tray.open.contains(&id));
        let title = wait.title();
        let source = match wait {
            Wait::Mcp(wait) => else_client::waits::source(wait),
            Wait::Job(job) => else_client::waits::job_source(job).to_owned(),
            Wait::Task(_) => String::new(),
        };
        let output = wait.output().map(str::to_owned);
        let elapsed = elapsed_since(wait.started_at(), Utc::now());
        let status = wait.status();
        let details = expanded.then(|| match wait {
            Wait::Mcp(wait) => mcp_details(wait),
            Wait::Job(job) => job_details(job),
            Wait::Task(_) => Vec::new(),
        });
        let raw = match wait {
            Wait::Mcp(wait) if expanded => wait.last_result.as_deref().map(|result| {
                let open = self.tray(bot).is_some_and(|tray| tray.raw.contains(&id));
                let shown: String = result.chars().take(SHOWN_RESULT).collect();
                let cut = if shown.len() < result.len() {
                    "…"
                } else {
                    ""
                };
                (open, format!("{shown}{cut}"))
            }),
            _ => None,
        };
        let link = match wait {
            Wait::Mcp(wait) => wait
                .last_result
                .as_deref()
                .and_then(first_link)
                .or_else(|| first_link(&wait.purpose)),
            Wait::Job(job) => job
                .purpose
                .as_deref()
                .and_then(first_link)
                .or_else(|| first_link(&job.command)),
            Wait::Task(_) => None,
        };
        v_flex()
            .id(SharedString::from(format!("tray-row-{id}")))
            .w_full()
            .min_w_0()
            .px_2()
            .py_2()
            .gap_1p5()
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|row| row.bg(theme.foreground.opacity(0.03)))
            .on_click(on_app(this, move |app, _, _, cx| {
                app.toggle_wait(bot, id, cx)
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap_2p5()
                    .child(
                        div()
                            .flex_none()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Hourglass)
                                    .small()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.clone()),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(source),
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(theme.muted_foreground.opacity(0.8))
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .flex_none()
                                            .rounded_full()
                                            .bg(theme.primary),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .child(status.unwrap_or_else(|| "Running".to_owned())),
                                    ),
                            )
                            .when_some(output, |column, output| {
                                column.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .pt_0p5()
                                        .text_xs()
                                        .whitespace_normal()
                                        .text_color(theme.muted_foreground)
                                        .font_family(theme.mono_font_family.clone())
                                        .child(output),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_none()
                            .items_end()
                            .gap_1()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .children(elapsed)
                                    .child(
                                        Icon::new(if expanded {
                                            IconName::ChevronDown
                                        } else {
                                            IconName::ChevronRight
                                        })
                                        .xsmall(),
                                    ),
                            )
                            .children(self.stop_button(wait, &title, this, cx)),
                    ),
            )
            .when_some(details, |row, details| {
                row.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .ml(px(38.))
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .children(details.into_iter().map(|(label, value, mono)| {
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .items_start()
                                .gap_2()
                                .child(div().flex_none().w(px(76.)).child(label))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_color(theme.foreground)
                                        .when(mono, |value| {
                                            value.font_family(theme.mono_font_family.clone())
                                        })
                                        .child(value),
                                )
                        }))
                        .when(link.is_some() || raw.is_some(), |details| {
                            details.child(
                                h_flex()
                                    .gap_1()
                                    .children(link.map(|url| {
                                        Button::new(SharedString::from(format!("tray-link-{id}")))
                                            .control(Tier::Ghost, Scale::Compact, false, cx)
                                            .icon(IconName::ExternalLink)
                                            .label("Open link")
                                            .accessibility_label(format!("Open {url}"))
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                cx.open_url(&url);
                                            })
                                    }))
                                    .children(raw.as_ref().map(|(open, _)| {
                                        Button::new(SharedString::from(format!("tray-raw-{id}")))
                                            .control(Tier::Ghost, Scale::Compact, false, cx)
                                            .label(if *open {
                                                "Hide last result"
                                            } else {
                                                "Show last result"
                                            })
                                            .on_click(on_app(this, move |app, _, _, cx| {
                                                cx.stop_propagation();
                                                app.toggle_raw(bot, id, cx)
                                            }))
                                    })),
                            )
                        })
                        .children(raw.filter(|(open, _)| *open).map(|(_, result)| {
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_color(theme.foreground)
                                .font_family(theme.mono_font_family.clone())
                                .child(result)
                        })),
                )
            })
            .into_any_element()
    }

    fn render_task_row(
        &self,
        d: &Delegation,
        sender_name: &str,
        this: &WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let bot = |id| self.bots.iter().find(|bot| bot.id == id);
        let target = d.target_bot_id;
        let name = bot(target).map_or(d.target_name.clone(), |b| b.name.clone());
        let now = Utc::now();
        let (badge, color) = match d.status {
            DelegationStatus::Queued => ("Queued", theme.muted_foreground),
            DelegationStatus::Running => ("Working", theme.primary),
            DelegationStatus::Completed => ("Replied", theme.success),
            DelegationStatus::Failed => ("Failed", theme.danger),
            DelegationStatus::Cancelled => ("Stopped", theme.muted_foreground),
            DelegationStatus::Unknown => ("Status unavailable", theme.muted_foreground),
        };
        let end = d.finished_at.filter(|_| d.status.settled()).unwrap_or(now);
        let elapsed = format_elapsed((end - d.created_at).num_seconds().max(0));
        let status = match d.status {
            DelegationStatus::Queued => "Waiting to start".to_owned(),
            DelegationStatus::Running => {
                let line = d
                    .progress
                    .as_deref()
                    .and_then(first_line)
                    .unwrap_or_else(|| "Working on it".to_owned());
                match d.updates {
                    0 | 1 => line,
                    n => format!("{line} · {n} updates"),
                }
            }
            _ => format!("{sender_name} reads this next"),
        };
        let avatar = bot(target).map(|b| {
            let avatar = bot_avatar(
                SharedString::from(format!("tray-{}", d.id)),
                b.avatar,
                px(28.),
            );
            if d.status == DelegationStatus::Running {
                avatar.working()
            } else {
                avatar.still()
            }
        });
        let dot = div().size(px(7.)).flex_none().rounded_full();
        let dot = if d.status == DelegationStatus::Queued {
            dot.border_1().border_color(color.opacity(0.8))
        } else {
            dot.bg(color)
        };
        let stop = self.stop_button(&Wait::Task(d), &format!("the task for {name}"), this, cx);
        h_flex()
            .id(SharedString::from(format!("tray-row-{}", d.id)))
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2p5()
            .px_2()
            .py_2()
            .rounded(theme.radius)
            .child(div().flex_none().size(px(28.)).children(avatar))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .px_1p5()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(color.opacity(0.5))
                                    .text_xs()
                                    .text_color(color)
                                    .child(badge),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(else_client::waits::one_line(&d.task)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(theme.muted_foreground.opacity(0.8))
                            .child(dot)
                            .child(div().min_w_0().truncate().child(status)),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(elapsed),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .children(bot(target).map(|b| {
                                Button::new(SharedString::from(format!("tray-open-{}", d.id)))
                                    .control(Tier::Ghost, Scale::Compact, false, cx)
                                    .label("Open chat")
                                    .accessibility_label(format!("Open chat with {}", b.name))
                                    .on_click(on_app(this, move |app, _, window, cx| {
                                        app.open_bot(target, window, cx)
                                    }))
                            }))
                            .children(stop),
                    ),
            )
            .into_any_element()
    }
}

/// Label, value, and whether the value is code.
type Detail = (&'static str, String, bool);

fn mcp_details(wait: &McpWait) -> Vec<Detail> {
    let mut details = vec![("Purpose", wait.purpose.clone(), false)];
    if let Some((label, event)) = else_client::waits::event_detail(wait) {
        details.push((label, event, false));
    }
    if !wait.tool.is_empty() {
        let every = if wait.interval_seconds > 0 {
            format!(" every {}", format_elapsed(wait.interval_seconds))
        } else {
            String::new()
        };
        let label = if else_client::waits::waking_event(wait).is_some() {
            "Fallback"
        } else {
            "Checks"
        };
        details.push((
            label,
            format!("{} on {}{every}", wait.tool, wait.mcp_id),
            false,
        ));
    }
    if let Some(deadline) = wait.deadline_at.as_deref().and_then(|at| at.parse().ok()) {
        details.push(("Gives up", super::message_row::short_stamp(deadline), false));
    }
    if let Some(status) = else_client::waits::status_detail(wait) {
        details.push(("Status", status, true));
    } else if let Some(line) = wait.last_result.as_deref().and_then(first_line) {
        let shown: String = line.chars().take(SHOWN_LINE).collect();
        details.push(("Last check", shown, true));
    }
    details
}

fn job_details(job: &ComputerJobWait) -> Vec<Detail> {
    job.purpose
        .iter()
        .map(|purpose| ("Purpose", purpose.clone(), false))
        .chain([
            ("Command", job.command.clone(), true),
            ("Job", job.job_id.to_string(), true),
        ])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{first_line, first_link, mcp_details};
    use else_wire::waits::{EventWatch, McpWait, McpWaitEvent};
    use uuid::Uuid;

    fn parked(event: Option<EventWatch>, status: Option<&str>) -> McpWait {
        McpWait {
            id: Uuid::from_u128(1),
            mcp_id: "t3code".into(),
            tool: "t3_thread_read".into(),
            purpose: "Codex run on #858".into(),
            status_pointer: "/thread/latestRunId".into(),
            interval_seconds: 3600,
            deadline_at: None,
            checks: 1,
            last_status: status.map(str::to_owned),
            last_result: Some("{\"error\":\"thread not found\"}\nmore".into()),
            event: event.map(|status| McpWaitEvent {
                name: "thread.run_settled".into(),
                status,
            }),
            created_at: None,
        }
    }

    #[test]
    fn an_event_wait_shows_its_poll_as_the_fallback() {
        let labels = |wait: &McpWait| -> Vec<(&str, String)> {
            mcp_details(wait)
                .into_iter()
                .map(|(label, value, _)| (label, value))
                .collect()
        };
        assert_eq!(
            labels(&parked(Some(EventWatch::Watching), Some("run:1085"))),
            [
                ("Purpose", "Codex run on #858".to_owned()),
                (
                    "Wakes on",
                    "thread.run_settled from t3code · watching".to_owned()
                ),
                (
                    "Fallback",
                    "t3_thread_read on t3code every 1h 00m".to_owned()
                ),
                ("Status", "/thread/latestRunId: run:1085".to_owned()),
            ]
        );
        assert_eq!(
            labels(&parked(Some(EventWatch::Dropped), None))[1..],
            [
                (
                    "Event",
                    "thread.run_settled from t3code · subscription failed, only checks wake the bot"
                        .to_owned()
                ),
                (
                    "Checks",
                    "t3_thread_read on t3code every 1h 00m".to_owned()
                ),
                ("Last check", "{\"error\":\"thread not found\"}".to_owned()),
            ]
        );
        assert_eq!(
            labels(&parked(None, None))[1].0,
            "Checks",
            "a wait without an event keeps its checks line"
        );
    }

    #[test]
    fn progress_shows_the_first_line_as_plain_text() {
        assert_eq!(
            first_line("\n**Opened** Search Console\nmore"),
            Some("Opened Search Console".to_owned())
        );
        assert_eq!(first_line("  \n"), None);
        assert_eq!(
            first_line("~~Drafting~~ Sent https://example.com/report"),
            Some("Drafting Sent https://example.com/report".to_owned())
        );
    }

    #[test]
    fn a_link_in_a_status_is_found_without_trailing_punctuation() {
        assert_eq!(
            first_link(r#"{"pr":"https://github.com/else-bot/else/pull/464","state":"open"}"#)
                .as_deref(),
            Some("https://github.com/else-bot/else/pull/464")
        );
        assert_eq!(
            first_link("See https://t3.example/t/42.").as_deref(),
            Some("https://t3.example/t/42")
        );
        assert_eq!(
            first_link(r#"{"text":"{\"link\":\"https://t3.example/t/465\"}"}"#).as_deref(),
            Some("https://t3.example/t/465"),
            "a link inside escaped JSON"
        );
        assert_eq!(first_link("no link here"), None);
    }
}

//! Settings › Usage: how much of each AI subscription is used, each limit
//! window's gauge, and the bots' shares of it, read every 10 seconds while
//! the pane shows. The wording follows the GPUI app's `connection/usage`
//! and `usage_ui`.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use else_wire::usage::{BotUsage, UsageReport, UsageSourceKind, UsageWindow};
use nsh_core::prelude::*;
use uuid::Uuid;

use super::poll::{Loaded, Poll};
use crate::scopes::{Lease, Registry as _, Scopes};
use crate::session::{self, Bots};
use crate::tsx::wire_name;

const REFRESH: Duration = Duration::from_secs(10);

/// The report and each provider's name.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub usage: UsageReport,
    pub labels: HashMap<String, String>,
}

impl Report {
    fn name(&self, id: &str) -> String {
        self.labels
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_owned())
    }
}

/// What the owner chose to look at.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Focus {
    pub provider: Option<String>,
    pub window: Option<i64>,
    pub show_more: bool,
    pub expanded: Option<Uuid>,
}

impl Focus {
    /// On `bot`, as a bot's details open the pane: its row expanded among
    /// every bot, under the provider it uses.
    pub fn on_bot(bot: Uuid) -> Self {
        Self {
            expanded: Some(bot),
            show_more: true,
            ..Self::default()
        }
    }

    /// Keeps the chosen provider while the report has it; otherwise the
    /// one an expanded bot uses, or the report's default.
    fn follow(&mut self, report: &UsageReport) {
        if report
            .providers
            .iter()
            .any(|provider| Some(&provider.provider_id) == self.provider.as_ref())
        {
            return;
        }
        self.provider = self
            .expanded
            .and_then(|bot| {
                report
                    .providers
                    .iter()
                    .find(|provider| provider.windows.iter().any(|w| w.bot(bot).is_some()))
            })
            .or_else(|| report.default_provider())
            .map(|provider| provider.provider_id.clone());
        self.window = None;
    }
}

pub fn percent(value: f64) -> String {
    let rounded = (value * 10.).round() / 10.;
    if rounded.fract() == 0. {
        format!("{rounded:.0}%")
    } else {
        format!("{rounded:.1}%")
    }
}

/// A bot's share: `42%`, and `<1%` for small use that is not none.
pub fn share(value: f64) -> String {
    if value > 0. && value < 0.005 {
        "<1%".into()
    } else {
        format!("{:.0}%", (value * 100.).round())
    }
}

pub fn sources(bot: &BotUsage) -> Vec<(UsageSourceKind, f64)> {
    let mut groups: Vec<(UsageSourceKind, f64)> = Vec::new();
    for source in &bot.sources {
        if let Some((_, amount)) = groups.iter_mut().find(|(kind, _)| *kind == source.source) {
            *amount += source.share;
        } else {
            groups.push((source.source, source.share));
        }
    }
    groups.sort_by(|a, b| b.1.total_cmp(&a.1));
    groups
}

pub fn source_summary(bot: &BotUsage) -> String {
    sources(bot)
        .iter()
        .map(|(kind, amount)| format!("{} {}", kind.label(), share(*amount)))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn local_time(value: DateTime<Utc>) -> String {
    value.with_timezone(&Local).format("%H:%M").to_string()
}

pub fn reset_in(value: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if value <= now {
        return "awaiting next reading".into();
    }
    let minutes = ((value - now).num_seconds() + 59) / 60;
    let days = minutes / 1440;
    let hours = minutes % 1440 / 60;
    let day = |days| if days == 1 { "day" } else { "days" };
    if days > 0 {
        if hours > 0 {
            format!("in {days} {} {hours} h", day(days))
        } else {
            format!("in {days} {}", day(days))
        }
    } else if hours > 0 {
        if minutes % 60 > 0 {
            format!("in {hours} h {} min", minutes % 60)
        } else {
            format!("in {hours} h")
        }
    } else {
        format!("in {minutes} min")
    }
}

fn resets(value: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if value <= now {
        return "Awaiting next reading".into();
    }
    let time = value
        .with_timezone(&Local)
        .format(if (value - now).num_hours() >= 24 {
            "%a %H:%M"
        } else {
            "%H:%M"
        })
        .to_string();
    format!("Resets {} · {time}", reset_in(value, now))
}

/// The bots under 1%, folded behind Show more: how many, and their share.
fn folded(bots: &[&BotUsage]) -> (usize, f64) {
    bots.iter()
        .filter(|bot| bot.share < 0.01)
        .fold((0, 0.), |(count, total), bot| {
            (count + 1, total + bot.share)
        })
}

/// A choice of a switch.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

/// A limit window's gauge.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Gauge {
    /// `5-hour limit`.
    pub title: String,
    /// `62% used`.
    pub used: String,
    pub percent: f64,
    /// `"muted"`, `"warning"` (80%) or `"danger"` (95%).
    pub tone: String,
    pub resets: Option<String>,
    /// `Your bots ≈ 51% · other use ≈ 11%`.
    pub split: Option<String>,
}

/// A bot's row of the table.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BotRow {
    pub bot: String,
    pub name: String,
    pub avatar_shape: Option<String>,
    pub avatar_color: Option<String>,
    pub initial: String,
    /// 0 to 1.
    pub share: f64,
    pub share_label: String,
    pub expanded: bool,
    /// `Tech Manager: Chat 44% · Routines 33%`, while expanded.
    pub sources: Option<String>,
}

/// The table of bots' shares.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Table {
    pub heading: String,
    /// The windows to switch between, when there are several.
    pub periods: Vec<Choice>,
    pub period: String,
    pub notes: Vec<String>,
    pub rows: Vec<BotRow>,
    /// `Show 3 more bots (about 1% together)` or `Show fewer bots`.
    pub more: Option<String>,
}

/// The pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct UsageState {
    /// `"loading"`, `"failed"`, `"empty"` or `"ready"`.
    pub view: String,
    pub error: Option<String>,
    pub providers: Vec<Choice>,
    pub provider: Option<String>,
    pub gauges: Vec<Gauge>,
    /// `Claude doesn't report subscription limits.`
    pub no_limits: Option<String>,
    /// `Reported by Claude at 14:05. Counts all your Claude use, …`
    pub reported: Option<String>,
    pub table: Option<Table>,
}

fn gauge(window: &UsageWindow, now: DateTime<Utc>) -> Option<Gauge> {
    let used = window.attribution.used()?;
    Some(Gauge {
        title: window.title(),
        used: format!("{} used", percent(used)),
        percent: used,
        tone: if used >= 95. {
            "danger"
        } else if used >= 80. {
            "warning"
        } else {
            "muted"
        }
        .into(),
        resets: window.attribution.resets_at().map(|at| resets(at, now)),
        split: window.attribution.outside().map(|outside| {
            format!(
                "Your bots ≈ {} · other use ≈ {}",
                percent((used - outside).max(0.)),
                percent(outside)
            )
        }),
    })
}

fn table(
    provider: &else_wire::usage::ProviderUsage,
    window: &UsageWindow,
    name: &str,
    focus: &Focus,
    bots: &Bots,
) -> Table {
    let mut list: Vec<&BotUsage> = window.bots.iter().collect();
    list.sort_by(|a, b| b.share.total_cmp(&a.share));
    let (small, small_share) = folded(&list);
    let periods: Vec<Choice> = provider
        .windows
        .iter()
        .filter(|w| w.attribution.used().is_some())
        .map(|w| Choice {
            value: w.minutes.to_string(),
            label: w.title(),
        })
        .collect();
    let notes = match (window.attribution.used(), window.attribution.outside()) {
        (Some(used), Some(outside)) => vec![format!(
            "Estimated. Together your bots used about {} of this limit.",
            percent((used - outside).max(0.).round()),
        )],
        (Some(used), None) => vec![
            format!(
                "Estimated. They compare your bots with each other and are not shares of the {} used.",
                percent(used)
            ),
            "Each bot's part of the limit isn't known yet.".into(),
        ],
        (None, _) => vec!["Estimated. They compare your bots with each other.".to_owned()],
    };
    let rows = list
        .into_iter()
        .filter(|bot| focus.show_more || bot.share >= 0.01)
        .map(|usage| {
            let avatar = bots
                .list
                .iter()
                .find(|bot| bot.id == usage.bot_id)
                .map(|bot| bot.avatar);
            let expanded = focus.expanded == Some(usage.bot_id);
            BotRow {
                bot: usage.bot_id.to_string(),
                name: usage.name.clone(),
                avatar_shape: avatar.map(|a| wire_name(&a.shape)),
                avatar_color: avatar.map(|a| wire_name(&a.color)),
                initial: usage
                    .name
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default(),
                share: usage.share.clamp(0., 1.),
                share_label: share(usage.share),
                expanded,
                sources: expanded.then(|| format!("{}: {}", usage.name, source_summary(usage))),
            }
        })
        .collect();
    Table {
        heading: format!("Share of your bots' {name} use {}", window.period()),
        periods: if periods.len() > 1 {
            periods
        } else {
            Vec::new()
        },
        period: window.minutes.to_string(),
        notes,
        rows,
        more: (small > 0).then(|| {
            if focus.show_more {
                "Show fewer bots".into()
            } else {
                format!(
                    "Show {small} more bots (about {} together)",
                    share(small_share)
                )
            }
        }),
    }
}

pub fn state(
    loaded: &Loaded<Report>,
    focus: &Focus,
    bots: &Bots,
    now: DateTime<Utc>,
) -> UsageState {
    let error = loaded
        .error()
        .map(|error| format!("Couldn't refresh usage. {error}"));
    let Some(report) = loaded.value() else {
        return UsageState {
            view: if matches!(loaded, Loaded::Loading) {
                "loading"
            } else {
                "failed"
            }
            .into(),
            error,
            ..Default::default()
        };
    };
    if report.usage.providers.is_empty() {
        return UsageState {
            view: "empty".into(),
            error,
            ..Default::default()
        };
    }
    let providers = report
        .usage
        .providers
        .iter()
        .map(|provider| Choice {
            value: provider.provider_id.clone(),
            label: report.name(&provider.provider_id),
        })
        .collect();
    let mut focus = focus.clone();
    focus.follow(&report.usage);
    let Some(provider) = report
        .usage
        .providers
        .iter()
        .find(|provider| Some(&provider.provider_id) == focus.provider.as_ref())
    else {
        return UsageState {
            view: "ready".into(),
            error,
            providers,
            ..Default::default()
        };
    };
    let name = report.name(&provider.provider_id);
    let gauges: Vec<Gauge> = provider
        .windows
        .iter()
        .filter_map(|w| gauge(w, now))
        .collect();
    let updated = provider
        .windows
        .iter()
        .filter_map(|w| w.attribution.observed_at())
        .max()
        .unwrap_or(report.usage.generated_at);
    UsageState {
        view: "ready".into(),
        error,
        providers,
        provider: focus.provider.clone(),
        no_limits: gauges
            .is_empty()
            .then(|| format!("{name} doesn't report subscription limits.")),
        reported: (!gauges.is_empty()).then(|| {
            format!(
                "Reported by {name} at {}. Counts all your {name} use, including outside else.bot.",
                local_time(updated)
            )
        }),
        gauges,
        table: provider
            .selected_window(focus.window)
            .map(|window| table(provider, window, &name, &focus, bots)),
    }
}

struct Open {
    poll: Rc<Poll<Report>>,
    focus: Signal<Focus>,
}

thread_local! {
    static OPEN: Scopes<(), Open> = Scopes::new("The Usage pane is closed.");
}

/// Closes the pane, as a switch of servers does.
pub(crate) fn close_all() {
    OPEN.close_all();
}

async fn fetch() -> Result<Report, String> {
    let client = session::current()?.client.clone();
    let (usage, capabilities) = futures_util::join!(client.clone().usage(), client.capabilities());
    let usage = usage.map_err(|error| error.to_string())?;
    // Without the server's names, a provider goes by its id.
    let labels = capabilities
        .map(|caps| {
            caps.providers
                .into_iter()
                .map(|p| (p.state.id, p.state.label))
                .collect()
        })
        .unwrap_or_default();
    Ok(Report { usage, labels })
}

fn change_focus(f: impl FnOnce(&mut Focus, Option<&UsageReport>)) -> Result<(), String> {
    let scope = OPEN.get(&())?;
    let report = scope
        .poll
        .loaded
        .with_untracked(|loaded| loaded.value().map(|r| r.usage.clone()));
    let _ = session::try_update(scope.focus, |focus| {
        if let Some(report) = &report {
            focus.follow(report);
        }
        f(focus, report.as_ref());
    });
    Ok(())
}

/// Settings › Usage.
#[module]
pub struct UsagePane;

#[module]
impl UsagePane {
    /// Opens the pane: reads usage now and every 10 seconds while it shows.
    /// The page's lease.
    pub fn open(_cx: &mut ModuleCx) -> Result<Lease, String> {
        session::current()?;
        OPEN.open((), || {
            let poll = Poll::new();
            poll.start(fetch, |_| REFRESH);
            Ok(Open {
                poll,
                focus: signal(Focus::default()),
            })
        })
    }

    /// Ends the page's `lease`; the last stops the pane's reads.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        OPEN.release(lease);
    }

    /// The pane, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<UsageState>, String> {
        let lent = OPEN.leased(lease)?;
        let (loaded, focus) = (lent.poll.loaded, lent.focus);
        Ok(lent.page().run(move || {
            computed(move || {
                let bots = session::bots().get();
                state(&loaded.get(), &focus.get(), &bots, Utc::now())
            })
        }))
    }

    /// Reads usage again now.
    pub fn retry(_cx: &mut ModuleCx) -> Result<(), String> {
        let poll = OPEN.get(&())?.poll.clone();
        spawn(async move { poll.read(&fetch).await });
        Ok(())
    }

    /// Shows provider `id`.
    pub fn choose_provider(id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        change_focus(|focus, _| {
            *focus = Focus {
                provider: Some(id),
                ..Focus::default()
            };
        })
    }

    /// Shows the window of `minutes` in the table.
    pub fn choose_period(minutes: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let minutes = minutes
            .parse::<i64>()
            .map_err(|_| "Unknown period.".to_owned())?;
        change_focus(|focus, _| {
            focus.window = Some(minutes);
            focus.expanded = None;
            focus.show_more = false;
        })
    }

    /// Shows or hides `bot`'s sources.
    pub fn toggle_bot(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = crate::ids::parse_id(&bot, "bot")?;
        change_focus(|focus, _| focus.expanded = (focus.expanded != Some(bot)).then_some(bot))
    }

    /// Shows the pane on `bot`, as its details' Usage › Open does.
    pub fn focus_bot(bot: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let bot = crate::ids::parse_id(&bot, "bot")?;
        change_focus(|focus, _| *focus = Focus::on_bot(bot))
    }

    /// Shows or folds the bots under 1%.
    pub fn toggle_more(_cx: &mut ModuleCx) -> Result<(), String> {
        change_focus(|focus, _| focus.show_more = !focus.show_more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use else_wire::usage::{Attribution, UsageSource};

    fn report() -> Report {
        Report {
            usage: serde_json::from_str(include_str!("../../../client/src/api/usage_fixture.json"))
                .unwrap(),
            labels: [("claude".to_owned(), "Claude".to_owned())].into(),
        }
    }

    #[test]
    fn shares_round_without_hiding_small_use() {
        assert_eq!(share(0.), "0%");
        assert_eq!(share(0.0049), "<1%");
        assert_eq!(share(0.005), "1%");
        assert_eq!(share(0.416), "42%");
    }

    #[test]
    fn resets_count_days_hours_and_minutes() {
        let now = Utc.with_ymd_and_hms(2026, 11, 16, 14, 0, 0).unwrap();
        assert_eq!(
            reset_in(now + chrono::Duration::minutes(11), now),
            "in 11 min"
        );
        assert_eq!(
            reset_in(now + chrono::Duration::hours(110), now),
            "in 4 days 14 h"
        );
        assert_eq!(
            reset_in(now + chrono::Duration::minutes(61), now),
            "in 1 h 1 min"
        );
        assert_eq!(reset_in(now, now), "awaiting next reading");
    }

    #[test]
    fn repeated_sources_of_older_servers_combine() {
        let bot = BotUsage {
            bot_id: Uuid::nil(),
            name: "Tech Manager".into(),
            share: 0.416,
            sources: [
                (UsageSourceKind::Chat, 0.444),
                (UsageSourceKind::Routine, 0.313),
                (UsageSourceKind::Delegated, 0.113),
                (UsageSourceKind::Delegated, 0.063),
                (UsageSourceKind::Delegated, 0.048),
                (UsageSourceKind::Routine, 0.018),
            ]
            .into_iter()
            .map(|(source, share)| UsageSource { source, share })
            .collect(),
        };
        assert_eq!(
            source_summary(&bot),
            "Chat 44% · Routines 33% · Asked by other bots 22%"
        );
    }

    #[test]
    fn the_pane_shows_the_default_provider_its_gauges_and_bots() {
        let now = Utc::now();
        let loaded = Loaded::Ready(report());
        let state = state(&loaded, &Focus::default(), &Bots::default(), now);
        assert_eq!(state.view, "ready");
        assert_eq!(state.provider.as_deref(), Some("claude"));
        assert_eq!(state.providers[0].label, "Claude");
        assert_eq!(
            state.providers[1].label, "grok",
            "a provider without a name goes by its id"
        );
        assert_eq!(state.gauges.len(), 2);
        let table = state.table.unwrap();
        assert_eq!(table.periods.len(), 2);
        assert!(table.heading.starts_with("Share of your bots' Claude use"));
        assert!(
            state
                .reported
                .unwrap()
                .starts_with("Reported by Claude at ")
        );
    }

    #[test]
    fn a_provider_without_limits_says_so_and_a_failed_read_keeps_the_report() {
        let mut report = report();
        for window in &mut report.usage.providers[1].windows {
            window.attribution = Attribution::Unreported;
        }
        let mut loaded = Loaded::Ready(report);
        loaded.settle(Err("Offline.".into()));
        let focus = Focus {
            provider: Some("grok".into()),
            ..Focus::default()
        };
        let state = state(&loaded, &focus, &Bots::default(), Utc::now());
        assert_eq!(
            state.no_limits.as_deref(),
            Some("grok doesn't report subscription limits.")
        );
        assert_eq!(
            state.error.as_deref(),
            Some("Couldn't refresh usage. Offline.")
        );
        assert!(state.gauges.is_empty());
    }

    #[test]
    fn a_bot_opened_from_its_details_shows_under_its_provider_expanded() {
        let loaded = Loaded::Ready(report());
        let travel = report().usage.providers[1].windows[0].bots[0].bot_id;
        let state = state(
            &loaded,
            &Focus::on_bot(travel),
            &Bots::default(),
            Utc::now(),
        );
        assert_eq!(state.provider.as_deref(), Some("grok"));
        let rows = state.table.unwrap().rows;
        let row = rows
            .iter()
            .find(|row| row.name == "Travel Planner")
            .unwrap();
        assert!(row.expanded);
        assert!(row.sources.is_some());
    }

    #[test]
    fn bots_under_one_percent_fold_behind_show_more() {
        let bot = |share| BotUsage {
            bot_id: Uuid::new_v4(),
            name: "Bot".into(),
            share,
            sources: vec![],
        };
        let bots = [bot(0.98), bot(0.01), bot(0.006), bot(0.004)];
        assert_eq!(folded(&bots.iter().collect::<Vec<_>>()), (2, 0.01));
    }
}

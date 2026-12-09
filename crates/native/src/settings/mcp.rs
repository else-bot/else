//! Settings → MCP: the MCPs installed once for every bot, each with its
//! service's favicon, and their removal for all bots.

use std::collections::HashMap;
use std::time::Duration;

use base64::Engine as _;
use else_client::request::Request;
use else_wire::mcp::InstalledMcp;
use nsh_core::prelude::*;

use super::{Listing, contains, normalize, removal_problem, remove_reconciled};
use crate::forms;
use crate::scopes::Lease;
use crate::session;

/// How often the list is read again while the pane shows, so an MCP a bot
/// installs meanwhile appears.
const POLL: Duration = Duration::from_secs(5);

/// One installed MCP.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct McpRow {
    /// What `remove` takes.
    pub id: String,
    pub name: String,
    pub description: String,
    /// "Installed by Helper · Dec 9".
    pub byline: String,
    /// Its first two letters, shown until its favicon loads.
    pub initials: String,
    /// Its service's favicon as a `data:` URI, once loaded.
    pub icon: Option<String>,
}

/// The MCP pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct McpState {
    /// The list has loaded: until then the pane says it is loading.
    pub loaded: bool,
    /// How many MCPs are installed, whatever the search shows.
    pub total: f64,
    /// The installed MCPs the search matches.
    pub rows: Vec<McpRow>,
    /// "Installed · 3".
    pub count: String,
    /// A removal is under way: removing another waits.
    pub removing: bool,
    /// Why the list did not load, or why a removal failed or may not have
    /// gone through.
    pub problem: Option<String>,
}

pub struct Pane {
    owner: Owner,
    list: Listing<InstalledMcp>,
    query: Signal<String>,
    /// Favicons by website: `None` while loading or when the service has none.
    icons: Signal<HashMap<String, Option<String>>>,
    removal: Signal<Request<String>>,
}

impl Pane {
    fn new() -> Self {
        let pane = Self {
            owner: Owner::current(),
            list: Listing::new(),
            query: signal(String::new()),
            icons: signal(HashMap::new()),
            removal: signal(Request::Idle),
        };
        pane.poll();
        pane
    }

    fn reload(&self) {
        let Ok(server) = session::current() else {
            return;
        };
        self.list
            .reload(self.owner, server.client.clone().installed_mcps());
    }

    /// Reads the list now and every [`POLL`] while the pane shows, and
    /// loads each new website's favicon once.
    fn poll(&self) {
        let (load, icons) = (self.list.load, self.icons);
        let (list, owner) = (self.list.clone(), self.owner);
        spawn(async move {
            loop {
                if let Ok(server) = session::current() {
                    list.reload(owner, server.client.clone().installed_mcps());
                }
                timer(POLL).await;
            }
        });
        effect(move || {
            let websites: Vec<String> = load.with(|load| {
                load.items()
                    .into_iter()
                    .flatten()
                    .filter_map(|mcp| mcp.website.clone())
                    .collect()
            });
            for website in websites {
                if icons.with_untracked(|known| known.contains_key(&website)) {
                    continue;
                }
                icons.update(|known| {
                    known.insert(website.clone(), None);
                });
                let Ok(server) = session::current() else {
                    return;
                };
                let client = server.client.clone();
                spawn(async move {
                    if let Some(png) = client.service_icon(website.clone()).await {
                        session::try_update(icons, |known| {
                            known.insert(website, Some(data_uri(&png)));
                        });
                    }
                });
            }
        });
    }

    fn state(&self) -> McpState {
        let query = self.query.with(|q| normalize(q));
        let icons = self.icons.get();
        let removal = self.removal.get();
        self.list.load.with(|load| {
            let all = load.items().unwrap_or_default();
            let rows: Vec<McpRow> = all
                .iter()
                .filter(|mcp| matches(mcp, &query))
                .map(|mcp| row(mcp, &icons))
                .collect();
            McpState {
                loaded: load.items().is_some(),
                total: all.len() as f64,
                count: format!("Installed · {}", rows.len()),
                rows,
                removing: removal.busy(),
                problem: removal_problem(&removal).or_else(|| load.error().map(str::to_owned)),
            }
        })
    }
}

fn data_uri(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

/// Whether the search `query` (trimmed and lowercased) finds `mcp` by its
/// name or what it does.
fn matches(mcp: &InstalledMcp, query: &str) -> bool {
    contains(&format!("{} {}", mcp.name, mcp.description), query)
}

fn row(mcp: &InstalledMcp, icons: &HashMap<String, Option<String>>) -> McpRow {
    let installed = chrono::DateTime::parse_from_rfc3339(&mcp.installed_at)
        .map(|at| format!(" · {}", at.format("%b %-d")))
        .unwrap_or_default();
    McpRow {
        id: mcp.id.clone(),
        name: mcp.name.clone(),
        description: mcp.description.clone(),
        byline: format!("Installed by {}{installed}", mcp.installed_by),
        initials: mcp.name.chars().take(2).collect(),
        icon: mcp
            .website
            .as_ref()
            .and_then(|website| icons.get(website).cloned().flatten()),
    }
}

/// Settings → MCP: the installed MCPs and their removal.
#[module]
pub struct SettingsMcp;

#[module]
impl SettingsMcp {
    /// Opens the pane: it loads the list, and reads it again while it shows.
    pub fn open(_cx: &mut ModuleCx) -> Lease {
        forms::open(Pane::new)
    }

    /// The pane, live.
    pub fn state(pane: Lease, _cx: &mut ModuleCx) -> Result<Memo<McpState>, String> {
        forms::state(pane, Pane::state)
    }

    /// Narrows the list to the MCPs whose name or description holds `query`.
    pub fn set_query(pane: Lease, query: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Pane>(pane)?.query.set(query);
        Ok(())
    }

    /// Reads the list again, and clears a removal's problem.
    pub fn reload(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if !pane.removal.with_untracked(Request::busy) {
            pane.removal.set(Request::Idle);
        }
        pane.reload();
        Ok(())
    }

    /// Removes MCP `id` for every bot, once the owner confirmed. A removal
    /// whose answer is lost counts as done once the list no longer has it.
    pub fn remove(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let client = session::current()?.client.clone();
        let list = pane.list.clone();
        session::submit(
            pane.removal,
            id,
            move |id| {
                let listed = client.clone();
                let gone = id.clone();
                remove_reconciled(client.remove_mcp(id), async move {
                    listed
                        .installed_mcps()
                        .await
                        .map(|all| all.iter().any(|mcp| mcp.id == gone))
                })
            },
            {
                let removal = pane.removal;
                move |()| {
                    if let Some(id) = removal.try_get().and_then(|r| r.pending().cloned()) {
                        list.edit(|all| all.retain(|mcp| mcp.id != id));
                    }
                    removal.try_set(Request::Idle);
                }
            },
        );
        Ok(())
    }

    /// Closes the pane.
    pub fn close(pane: Lease, _cx: &mut ModuleCx) {
        forms::close(pane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mcp(name: &str, website: Option<&str>) -> InstalledMcp {
        InstalledMcp {
            id: name.to_lowercase(),
            name: name.into(),
            description: "Read and send messages".into(),
            installed_by: "Helper".into(),
            installed_at: "2026-12-09T10:00:00Z".into(),
            transport: None,
            website: website.map(str::to_owned),
        }
    }

    #[test]
    fn a_row_names_who_installed_it_and_shows_its_icon_once_loaded() {
        let icons = HashMap::from([("https://linear.app".to_owned(), Some("data:x".to_owned()))]);
        let shown = row(&mcp("Linear", Some("https://linear.app")), &icons);
        assert_eq!(shown.byline, "Installed by Helper · Dec 9");
        assert_eq!(shown.initials, "Li");
        assert_eq!(shown.icon.as_deref(), Some("data:x"));
        assert_eq!(row(&mcp("Slack", None), &icons).icon, None);
    }

    #[test]
    fn the_search_finds_an_mcp_by_name_or_description() {
        let linear = mcp("Linear", None);
        assert!(matches(&linear, ""));
        assert!(matches(&linear, "linear"));
        assert!(matches(&linear, "send messages"));
        assert!(!matches(&linear, "calendar"));
    }

    #[test]
    fn a_favicon_is_a_png_data_uri() {
        assert_eq!(data_uri(&[1, 2, 3]), "data:image/png;base64,AQID");
    }
}

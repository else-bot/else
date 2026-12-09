//! Settings → Skills: the skills installed on the server, each with who it
//! serves and whether its key is set; a skill's files and key once its row
//! opens, and its deletion.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use else_client::request::Request;
use else_wire::skills::{InstalledSkill, SkillScope};
use nsh_core::prelude::*;

use super::{Listing, contains, normalize, removal_problem, remove_reconciled};
use crate::asks::skill;
use crate::forms;
use crate::room::{SecretValue, SkillFileItem, SkillFiles};
use crate::scopes::Lease;
use crate::session;

/// How often the list is read again while the pane shows.
const POLL: Duration = Duration::from_secs(5);

/// One installed skill.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillRow {
    /// What the pane's actions take.
    pub id: String,
    pub name: String,
    pub description: String,
    /// "All bots", or the bot it was installed for.
    pub access: String,
    /// "Key set" or "Key missing"; none when it takes no key.
    pub key: Option<String>,
    pub key_stored: bool,
    /// Its row is open.
    pub expanded: bool,
    /// Shared with every bot: deleting it asks "for every bot".
    pub shared: bool,
}

/// The open row's detail.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillDetail {
    pub id: String,
    pub description: String,
    /// "repo / path @ commit".
    pub source: String,
    /// Where the source opens.
    pub source_url: String,
    /// "Installed by Helper · Dec 9, 2026".
    pub byline: String,
    /// The variables its key fills; empty when it takes none.
    pub env: Vec<String>,
    /// "Key" or "Keys".
    pub key_title: String,
    /// "API_KEY · set · ••••", while a stored key shows.
    pub key_line: Option<String>,
    /// The key fields show, to add or replace it.
    pub editing_key: bool,
    /// "Saved as the task secret github. Never shown in chat."
    pub key_note: String,
}

/// The Skills pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct SkillsState {
    pub loaded: bool,
    /// How many skills are installed, whatever the search shows.
    pub total: f64,
    pub rows: Vec<SkillRow>,
    /// "Installed · 3".
    pub count: String,
    pub detail: Option<SkillDetail>,
    /// A key save or a deletion is under way.
    pub busy: bool,
    pub problem: Option<String>,
}

/// What the pane sends: a key saved (`Some`) or cleared, or a deletion.
#[derive(Clone, PartialEq)]
enum Op {
    Key {
        id: String,
        secret: String,
        keys: Option<skill::Keys>,
    },
    Remove(String),
}

impl std::fmt::Debug for Op {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key { id, keys, .. } => f
                .debug_struct("Key")
                .field("id", id)
                .field("keys", keys)
                .finish(),
            Self::Remove(id) => f.debug_tuple("Remove").field(id).finish(),
        }
    }
}

/// Which row is open, and whether its key fields show.
#[derive(Debug, Clone, PartialEq)]
enum Open {
    None,
    Row { id: String, replacing: bool },
}

pub struct Pane {
    owner: Owner,
    list: Listing<InstalledSkill>,
    query: Signal<String>,
    open: Signal<Open>,
    /// Each opened skill's files, by id, kept while the pane shows.
    files: Signal<HashMap<String, BTreeMap<String, String>>>,
    request: Signal<Request<Op>>,
}

impl Pane {
    fn new() -> Self {
        let pane = Self {
            owner: Owner::current(),
            list: Listing::new(),
            query: signal(String::new()),
            open: signal(Open::None),
            files: signal(HashMap::new()),
            request: signal(Request::Idle),
        };
        let (list, owner) = (pane.list.clone(), pane.owner);
        spawn(async move {
            loop {
                if let Ok(server) = session::current() {
                    list.reload(owner, server.client.clone().installed_skills());
                }
                timer(POLL).await;
            }
        });
        // A row whose skill went closes.
        let (load, open) = (pane.list.load, pane.open);
        effect(move || {
            let Open::Row { id, .. } = open.get() else {
                return;
            };
            let gone = load.with(|load| {
                load.items()
                    .is_some_and(|all| !all.iter().any(|skill| skill.id == id))
            });
            if gone {
                open.set(Open::None);
            }
        });
        pane
    }

    fn state(&self) -> SkillsState {
        let query = self.query.with(|q| normalize(q));
        let open = self.open.get();
        let request = self.request.get();
        self.list.load.with(|load| {
            let all = load.items().unwrap_or_default();
            let rows: Vec<SkillRow> = all
                .iter()
                .filter(|skill| matches(skill, &query))
                .map(|skill| row(skill, &open))
                .collect();
            let detail = match &open {
                Open::Row { id, replacing } => all
                    .iter()
                    .find(|skill| &skill.id == id)
                    .map(|skill| detail(skill, *replacing)),
                Open::None => None,
            };
            SkillsState {
                loaded: load.items().is_some(),
                total: all.len() as f64,
                count: format!("Installed · {}", rows.len()),
                rows,
                detail,
                busy: request.busy(),
                // Both are safe to repeat: a key is written whole, and deleting a
                // deleted skill counts as done.
                problem: removal_problem(&request).or_else(|| load.error().map(str::to_owned)),
            }
        })
    }
}

fn matches(skill: &InstalledSkill, query: &str) -> bool {
    contains(&format!("{} {}", skill.name, skill.description), query)
}

fn row(skill: &InstalledSkill, open: &Open) -> SkillRow {
    SkillRow {
        id: skill.id.clone(),
        name: skill.name.clone(),
        description: skill.description.clone(),
        access: skill.access(),
        key: (!skill.env.is_empty()).then(|| {
            if skill.key_stored {
                "Key set"
            } else {
                "Key missing"
            }
            .to_owned()
        }),
        key_stored: skill.key_stored,
        expanded: matches!(open, Open::Row { id, .. } if *id == skill.id),
        shared: skill.scope == SkillScope::All,
    }
}

fn detail(skill: &InstalledSkill, replacing: bool) -> SkillDetail {
    let installer = if skill.installed_by_name.is_empty() {
        skill.installed_by.to_string()
    } else {
        skill.installed_by_name.clone()
    };
    let shows_stored = skill.key_stored && !replacing;
    SkillDetail {
        id: skill.id.clone(),
        description: skill.description.clone(),
        source: skill.source.label(),
        source_url: skill.source.url.clone(),
        byline: format!(
            "Installed by {installer} · {}",
            skill.installed_at.format("%b %-d, %Y")
        ),
        env: skill.env.clone(),
        key_title: if skill.env.len() == 1 { "Key" } else { "Keys" }.into(),
        key_line: shows_stored.then(|| format!("{} · set · ••••", skill.env.join(", "))),
        editing_key: !skill.env.is_empty() && !shows_stored,
        key_note: format!(
            "Saved as the task secret {}. Never shown in chat.",
            skill.secret
        ),
    }
}

/// Settings → Skills.
#[module]
pub struct SettingsSkills;

#[module]
impl SettingsSkills {
    /// Opens the pane: it loads the list, and reads it again while it shows.
    pub fn open(_cx: &mut ModuleCx) -> Lease {
        forms::open(Pane::new)
    }

    /// The pane, live.
    pub fn state(pane: Lease, _cx: &mut ModuleCx) -> Result<Memo<SkillsState>, String> {
        forms::state(pane, Pane::state)
    }

    /// Narrows the list to the skills whose name or description holds `query`.
    pub fn set_query(pane: Lease, query: String, _cx: &mut ModuleCx) -> Result<(), String> {
        forms::get::<Pane>(pane)?.query.set(query);
        Ok(())
    }

    /// Reads the list again, and clears the last action's problem.
    pub fn reload(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if !pane.request.with_untracked(Request::busy) {
            pane.request.set(Request::Idle);
        }
        if let Ok(server) = session::current() {
            pane.list
                .reload(pane.owner, server.client.clone().installed_skills());
        }
        Ok(())
    }

    /// Opens skill `id`'s row, or closes it when it is open.
    pub fn toggle(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if pane.request.with_untracked(Request::busy) {
            return Ok(());
        }
        pane.open.update(|open| {
            *open = match open {
                Open::Row { id: now, .. } if *now == id => Open::None,
                _ => Open::Row {
                    id,
                    replacing: false,
                },
            }
        });
        Ok(())
    }

    /// Shows the key fields of the open row, to replace its stored key.
    pub fn edit_key(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        pane.open.update(|open| {
            if let Open::Row { replacing, .. } = open {
                *replacing = true;
            }
        });
        Ok(())
    }

    /// Skill `id`'s files with their text, as installed; loaded once while
    /// the pane shows.
    pub async fn files(pane: Lease, id: String) -> Result<SkillFiles, String> {
        let pane = forms::get::<Pane>(pane)?;
        let skill = pane
            .list
            .load
            .with_untracked(|load| {
                load.items()
                    .and_then(|all| all.iter().find(|skill| skill.id == id).cloned())
            })
            .ok_or("This skill is no longer installed.")?;
        let known = pane.files.with_untracked(|files| files.get(&id).cloned());
        let contents = match known {
            Some(contents) => contents,
            None => {
                let client = session::current()?.client.clone();
                let contents = client
                    .skill_detail(id.clone())
                    .await
                    .map_err(|err| session::redact_keys(err.to_string()))?
                    .contents;
                session::try_update(pane.files, |files| {
                    files.insert(id, contents.clone());
                });
                contents
            }
        };
        Ok(files_of(&skill, contents))
    }

    /// Saves the open skill's key from `values`, one per variable, or clears
    /// it with none.
    pub fn save_key(
        pane: Lease,
        values: Option<Vec<SecretValue>>,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let Open::Row { id, .. } = pane.open.get_untracked() else {
            return Ok(());
        };
        let skill = pane
            .list
            .load
            .with_untracked(|load| {
                load.items()
                    .and_then(|all| all.iter().find(|skill| skill.id == id).cloned())
            })
            .ok_or("This skill is no longer installed.")?;
        let keys = match values {
            Some(values) => {
                let typed = values.into_iter().map(|v| (v.name, v.value)).collect();
                match skill::keys(&skill.env, &typed)? {
                    Some(keys) => Some(keys),
                    None => {
                        return Err("Fill in every key first.".into());
                    }
                }
            }
            None => None,
        };
        let saved = keys.is_some();
        let client = session::current()?.client.clone();
        let (list, open, request) = (pane.list.clone(), pane.open, pane.request);
        session::submit(
            request,
            Op::Key {
                id: id.clone(),
                secret: skill.secret.clone(),
                keys,
            },
            move |op| {
                let Op::Key { secret, keys, .. } = op else {
                    unreachable!("a key op")
                };
                client.save_skill_key(secret, keys.map(|k| k.0))
            },
            move |()| {
                list.edit(|all| {
                    if let Some(skill) = all.iter_mut().find(|skill| skill.id == id) {
                        skill.key_stored = saved;
                    }
                });
                session::try_update(open, |open| {
                    if let Open::Row { replacing, .. } = open {
                        *replacing = false;
                    }
                });
                // The values typed are dropped with the request.
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Deletes skill `id`, once the owner confirmed. A deletion whose answer
    /// is lost counts as done once the list no longer has it.
    pub fn remove(pane: Lease, id: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let client = session::current()?.client.clone();
        let (list, open, request) = (pane.list.clone(), pane.open, pane.request);
        let gone = id.clone();
        session::submit(
            request,
            Op::Remove(id),
            move |op| {
                let Op::Remove(id) = op else {
                    unreachable!("a removal")
                };
                let listed = client.clone();
                let wanted = id.clone();
                remove_reconciled(client.remove_skill(id), async move {
                    listed
                        .installed_skills()
                        .await
                        .map(|all| all.iter().any(|skill| skill.id == wanted))
                })
            },
            move |()| {
                list.edit(|all| all.retain(|skill| skill.id != gone));
                session::try_update(open, |open| {
                    if matches!(open, Open::Row { id, .. } if *id == gone) {
                        *open = Open::None;
                    }
                });
                request.try_set(Request::Idle);
            },
        );
        Ok(())
    }

    /// Closes the pane; what was typed or loaded goes with it.
    pub fn close(pane: Lease, _cx: &mut ModuleCx) {
        forms::close(pane);
    }
}

fn files_of(skill: &InstalledSkill, mut contents: BTreeMap<String, String>) -> SkillFiles {
    SkillFiles {
        files: skill
            .files
            .iter()
            .map(|file| SkillFileItem {
                path: file.path.clone(),
                detail: skill::file_detail(file),
                body: contents.remove(&file.path),
            })
            .collect(),
        footer: format!("From {}", skill.source.label()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use else_wire::skills::{SkillFile, SkillSource};
    use uuid::Uuid;

    fn skill(env: &[&str], key_stored: bool) -> InstalledSkill {
        InstalledSkill {
            id: "github".into(),
            name: "GitHub".into(),
            description: "Read issues and pull requests".into(),
            source: SkillSource {
                url: "https://github.com/acme/skills".into(),
                repo: "acme/skills".into(),
                path: "github".into(),
                commit: "0123456789".into(),
            },
            scope: SkillScope::All,
            bot_id: None,
            bot_name: None,
            installed_by: Uuid::nil(),
            installed_by_name: "Helper".into(),
            installed_at: "2026-12-09T10:00:00Z".parse().unwrap(),
            files: vec![SkillFile {
                path: "SKILL.md".into(),
                size: 120,
                script: false,
            }],
            env: env.iter().map(|s| (*s).to_owned()).collect(),
            secret: "github".into(),
            key_stored,
        }
    }

    #[test]
    fn a_row_says_whether_its_key_is_set() {
        assert_eq!(row(&skill(&[], false), &Open::None).key, None);
        assert_eq!(
            row(&skill(&["API_KEY"], false), &Open::None).key.as_deref(),
            Some("Key missing")
        );
        let open = Open::Row {
            id: "github".into(),
            replacing: false,
        };
        let shown = row(&skill(&["API_KEY"], true), &open);
        assert_eq!(shown.key.as_deref(), Some("Key set"));
        assert!(shown.expanded);
        assert_eq!(shown.access, "All bots");
    }

    #[test]
    fn an_open_row_shows_a_stored_key_until_it_is_replaced() {
        let stored = skill(&["API_KEY", "ORG"], true);
        let shown = detail(&stored, false);
        assert_eq!(shown.key_line.as_deref(), Some("API_KEY, ORG · set · ••••"));
        assert!(!shown.editing_key);
        assert_eq!(shown.key_title, "Keys");
        assert_eq!(shown.byline, "Installed by Helper · Dec 9, 2026");
        assert_eq!(
            shown.key_note,
            "Saved as the task secret github. Never shown in chat."
        );
        let replacing = detail(&stored, true);
        assert_eq!(replacing.key_line, None);
        assert!(replacing.editing_key);
        assert!(detail(&skill(&["API_KEY"], false), false).editing_key);
        assert!(!detail(&skill(&[], false), false).editing_key);
    }

    #[test]
    fn files_carry_their_text_when_the_server_has_it() {
        let files = files_of(
            &skill(&[], false),
            BTreeMap::from([("SKILL.md".to_owned(), "# GitHub".to_owned())]),
        );
        assert_eq!(files.files[0].body.as_deref(), Some("# GitHub"));
        assert_eq!(files.footer, "From acme/skills / github @ 0123456");
    }

    #[test]
    fn a_key_op_never_prints_its_values() {
        let op = Op::Key {
            id: "github".into(),
            secret: "github".into(),
            keys: Some(skill::Keys(BTreeMap::from([(
                "API_KEY".to_owned(),
                "hunter2".to_owned(),
            )]))),
        };
        assert!(!format!("{op:?}").contains("hunter2"));
    }
}

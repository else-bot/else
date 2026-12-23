//! Settings → Vault: the logins saved once for every bot on the server.
//! Adding or editing an entry, revealing its values and deleting it. Values
//! live only in the phase that shows or sends them: hiding, any other
//! action, or closing the pane drops them.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use else_client::api::{
    PatchSecret, SaveSecret, valid_secret_name, valid_secret_var, validate_secret_metadata,
    vault_last_used,
};
use else_wire::secrets::VaultEntry;
use nsh_core::prelude::*;

use super::{Listing, contains, normalize, remove_reconciled};
use crate::api::ClientError;
use crate::forms;
use crate::room::SecretValue;
use crate::scopes::Lease;
use crate::session;

/// How often the list is read again while the pane shows.
const POLL: Duration = Duration::from_secs(15);

/// Values shorter than this are not redacted from output (the server's
/// `MIN_REDACTED`), so the owner is told which fields they are.
const MIN_REDACTED: usize = 4;

const SAVE_UNKNOWN: &str =
    "The server may have saved this entry. Refresh the Vault to check before making changes.";
const DELETE_UNKNOWN: &str =
    "The server may have deleted this entry. Refresh the Vault to check before making changes.";

/// Where the pane is. Revealed values exist only in `Revealed`.
#[derive(Clone, PartialEq)]
enum Phase {
    Browsing,
    /// The editor shows, for a new entry or `original`.
    Editing {
        original: Option<VaultEntry>,
    },
    /// The editor's entry is being saved; it stays shown.
    Saving {
        original: Option<VaultEntry>,
    },
    /// Reveal `attempt` of entry `name` is under way; only its own answer
    /// lands.
    Revealing {
        name: String,
        attempt: u64,
    },
    Revealed {
        name: String,
        env: BTreeMap<String, String>,
    },
    Deleting(String),
    /// A save or deletion whose outcome is unknown: Refresh checks it.
    Unconfirmed(&'static str),
}

impl std::fmt::Debug for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Revealed { name, .. } => f
                .debug_struct("Revealed")
                .field("name", name)
                .finish_non_exhaustive(),
            Self::Browsing => f.write_str("Browsing"),
            Self::Editing { .. } => f.write_str("Editing"),
            Self::Saving { .. } => f.write_str("Saving"),
            Self::Revealing { name, attempt } => f
                .debug_struct("Revealing")
                .field("name", name)
                .field("attempt", attempt)
                .finish(),
            Self::Deleting(name) => f.debug_tuple("Deleting").field(name).finish(),
            Self::Unconfirmed(why) => f.debug_tuple("Unconfirmed").field(why).finish(),
        }
    }
}

impl Phase {
    /// Whether nothing is under way, so a new action may start.
    fn idle(&self) -> bool {
        matches!(
            self,
            Self::Browsing | Self::Revealed { .. } | Self::Unconfirmed(_)
        )
    }

    /// The phase once the search changed. A filter can hide the revealed
    /// row and its Hide button, so revealed values and a reveal under way
    /// go instead of waiting for the query to clear.
    fn searched(self) -> Self {
        match self {
            Self::Revealing { .. } | Self::Revealed { .. } => Self::Browsing,
            other => other,
        }
    }

    /// Whether the answer to reveal `attempt` of `name` may land: it is
    /// still the one under way, not one the search or another action ended.
    fn awaits_reveal(&self, name: &str, attempt: u64) -> bool {
        matches!(self, Self::Revealing { name: n, attempt: a } if n == name && *a == attempt)
    }
}

thread_local! {
    /// Numbers each reveal, so a late answer never lands on a later one.
    static REVEALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// One revealed value.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VaultValue {
    pub name: String,
    pub value: String,
}

/// One saved entry.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VaultRow {
    /// Its slug: what the actions take.
    pub name: String,
    /// Its description, or its slug when it has none.
    pub title: String,
    /// "PASSWORD, TOTP · x_login · x.com".
    pub detail: String,
    /// "by Helper 3h ago", or "Never used".
    pub last_used: String,
    /// "Updated Dec 9, 2026 · Used in browser", while revealed.
    pub updated: Option<String>,
    /// Its values, while revealed.
    pub revealed: Option<Vec<VaultValue>>,
    /// Its reveal is under way.
    pub revealing: bool,
}

/// One field of the editor as it opens.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VaultField {
    pub name: String,
    /// Saved already: an empty value keeps it.
    pub stored: bool,
}

/// The editor, while it shows.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VaultEditor {
    /// An existing entry: its slug cannot change.
    pub editing: bool,
    /// "Edit entry" or "Add entry".
    pub title: String,
    pub name: String,
    pub description: String,
    pub website: String,
    pub fields: Vec<VaultField>,
    pub saving: bool,
    /// "Saving…" or "Save entry".
    pub save_label: String,
}

/// The Vault pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct VaultState {
    pub loaded: bool,
    pub total: f64,
    pub rows: Vec<VaultRow>,
    /// "Saved · 3".
    pub count: String,
    pub editor: Option<VaultEditor>,
    /// An action is under way: the others wait.
    pub busy: bool,
    /// What the last action did.
    pub notice: Option<String>,
    /// Why the last action failed, or that its outcome is unknown.
    pub problem: Option<String>,
}

pub struct Pane {
    owner: Owner,
    list: Listing<VaultEntry>,
    query: Signal<String>,
    phase: Signal<Phase>,
    notice: Signal<Option<String>>,
    error: Signal<Option<String>>,
}

impl Pane {
    fn new() -> Self {
        let pane = Self {
            owner: Owner::current(),
            list: Listing::new(),
            query: signal(String::new()),
            phase: signal(Phase::Browsing),
            notice: signal(None),
            error: signal(None),
        };
        let (list, owner) = (pane.list.clone(), pane.owner);
        spawn(async move {
            loop {
                if let Ok(server) = session::current() {
                    list.reload(owner, server.client.clone().vault());
                }
                timer(POLL).await;
            }
        });
        pane
    }

    fn reload(&self) {
        if let Ok(server) = session::current() {
            self.list.reload(self.owner, server.client.clone().vault());
        }
    }

    /// Starts an action from an idle phase: drops revealed values and the
    /// last action's lines. False while another action is under way.
    fn begin(&self, next: Phase) -> bool {
        if !self.phase.with_untracked(Phase::idle) {
            return false;
        }
        self.phase.set(next);
        self.notice.set(None);
        self.error.set(None);
        true
    }

    fn state(&self) -> VaultState {
        let query = self.query.with(|q| normalize(q));
        let phase = self.phase.get();
        let now = chrono::Utc::now();
        self.list.load.with(|load| {
            let all = load.items().unwrap_or_default();
            let rows: Vec<VaultRow> = all
                .iter()
                .filter(|entry| matches(entry, &query))
                .map(|entry| row(entry, &phase, now))
                .collect();
            VaultState {
                loaded: load.items().is_some(),
                total: all.len() as f64,
                count: format!("Saved · {}", rows.len()),
                rows,
                editor: editor(&phase),
                busy: !phase.idle(),
                notice: self.notice.get(),
                problem: problem(&phase, self.error.get(), load.error()),
            }
        })
    }
}

fn problem(phase: &Phase, error: Option<String>, load: Option<&str>) -> Option<String> {
    let error = error.map(session::redact_keys);
    match (phase, error) {
        (Phase::Unconfirmed(why), Some(error)) => Some(format!("{error} {why}")),
        (Phase::Unconfirmed(why), None) => Some((*why).to_owned()),
        (_, Some(error)) => Some(error),
        (_, None) => load.map(str::to_owned),
    }
}

fn editor(phase: &Phase) -> Option<VaultEditor> {
    let (original, saving) = match phase {
        Phase::Editing { original } => (original, false),
        Phase::Saving { original } => (original, true),
        _ => return None,
    };
    let fields = match original {
        Some(entry) => entry
            .env
            .iter()
            .map(|name| VaultField {
                name: name.clone(),
                stored: true,
            })
            .collect(),
        None => vec![VaultField::default()],
    };
    Some(VaultEditor {
        editing: original.is_some(),
        title: if original.is_some() {
            "Edit entry"
        } else {
            "Add entry"
        }
        .into(),
        name: original
            .as_ref()
            .map(|e| e.name.clone())
            .unwrap_or_default(),
        description: original
            .as_ref()
            .map(|e| e.description.clone())
            .unwrap_or_default(),
        website: original
            .as_ref()
            .and_then(|e| e.website.clone())
            .unwrap_or_default(),
        fields,
        saving,
        save_label: if saving { "Saving…" } else { "Save entry" }.into(),
    })
}

/// Whether an entry's title, slug, website or a field name contains `query`.
fn matches(entry: &VaultEntry, query: &str) -> bool {
    [&entry.description, &entry.name]
        .into_iter()
        .chain(entry.website.as_ref())
        .chain(&entry.env)
        .any(|text| contains(text, query))
}

fn row(entry: &VaultEntry, phase: &Phase, now: chrono::DateTime<chrono::Utc>) -> VaultRow {
    let place = std::iter::once(entry.name.as_str())
        .chain(entry.website.as_deref())
        .collect::<Vec<_>>()
        .join(" · ");
    let fields = entry.env.join(", ");
    let revealed = match phase {
        Phase::Revealed { name, env } if *name == entry.name => Some(
            env.iter()
                .map(|(name, value)| VaultValue {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect(),
        ),
        _ => None,
    };
    VaultRow {
        name: entry.name.clone(),
        title: if entry.description.is_empty() {
            entry.name.clone()
        } else {
            entry.description.clone()
        },
        detail: if fields.is_empty() {
            place
        } else {
            format!("{fields} · {place}")
        },
        last_used: vault_last_used(entry.last_used.as_ref(), now),
        updated: revealed.is_some().then(|| {
            format!(
                "Updated {}{}",
                entry.updated_at.format("%b %-d, %Y"),
                entry
                    .last_used
                    .as_ref()
                    .map(|last| format!(" · Used in {}", last.r#use.as_str()))
                    .unwrap_or_default()
            )
        }),
        revealed,
        revealing: matches!(phase, Phase::Revealing { name, .. } if *name == entry.name),
    }
}

/// The editor's fields as typed, each with whether it was saved already.
/// A saved field left empty keeps its value.
pub(crate) fn collect_fields(
    fields: impl Iterator<Item = (String, String, bool)>,
) -> Result<BTreeMap<String, String>, String> {
    let mut seen = BTreeSet::new();
    let mut env = BTreeMap::new();
    for (name, value, stored) in fields {
        if !valid_secret_var(&name) {
            return Err("Use field names like PASSWORD or TOTP_SECRET. System variables such as PATH, HOME, LD_* and ELSE_* are reserved.".into());
        }
        if !seen.insert(name.clone()) {
            return Err(format!("{name} appears more than once."));
        }
        if seen.len() > 16 {
            return Err("Keep between 1 and 16 fields.".into());
        }
        if value.is_empty() {
            if stored {
                continue;
            }
            return Err(format!("Fill in {name} first."));
        }
        if value.len() > 4096 {
            return Err(format!("Keep {name} within 4096 bytes."));
        }
        env.insert(name, value);
    }
    if seen.is_empty() {
        return Err("Keep between 1 and 16 fields.".into());
    }
    Ok(env)
}

/// Fields an edit drops: in the stored entry but no longer in the form.
fn removed(old: &[String], kept: &[String]) -> Vec<String> {
    old.iter()
        .filter(|name| !kept.contains(name))
        .cloned()
        .collect()
}

fn short_fields(env: &BTreeMap<String, String>) -> Vec<String> {
    env.iter()
        .filter(|(_, value)| value.len() < MIN_REDACTED)
        .map(|(name, _)| name.clone())
        .collect()
}

fn saved_notice(short: &[String]) -> String {
    if short.is_empty() {
        "Saved in the Vault.".into()
    } else {
        format!(
            "Saved. These fields have values shorter than 4 bytes and cannot be redacted from output: {}.",
            short.join(", ")
        )
    }
}

/// What a save sends, checked: a new entry, or an edit of `original`.
enum Save {
    Create(String, SaveSecret),
    Patch(String, PatchSecret, Vec<String>),
}

fn prepare(
    original: Option<&VaultEntry>,
    taken: &[VaultEntry],
    name: String,
    description: String,
    website: String,
    fields: Vec<SecretValue>,
) -> Result<Save, String> {
    let name = original.map(|o| o.name.clone()).unwrap_or(name);
    if !valid_secret_name(&name) {
        return Err("Use a slug starting with a letter, with lowercase letters, digits, _ or -, up to 40 characters.".into());
    }
    if original.is_none() && taken.iter().any(|e| e.name == name) {
        return Err("That slug already exists. Edit its entry to change saved fields.".into());
    }
    let website = validate_secret_metadata(&description, &website)?;
    let stored: &[String] = original.map(|o| o.env.as_slice()).unwrap_or_default();
    let names: Vec<String> = fields.iter().map(|f| f.name.trim().to_owned()).collect();
    let env = collect_fields(fields.into_iter().map(|f| {
        let name = f.name.trim().to_owned();
        let kept = stored.contains(&name);
        (name, f.value, kept)
    }))?;
    Ok(match original {
        None => Save::Create(
            name,
            SaveSecret {
                env,
                description,
                website,
            },
        ),
        Some(old) => {
            let short = short_fields(&env);
            Save::Patch(
                name,
                PatchSecret {
                    description,
                    website,
                    set: env,
                    remove: removed(&old.env, &names),
                },
                short,
            )
        }
    })
}

/// How a save or deletion ended: `Unknown` keeps the owner from repeating a
/// write the server may have applied.
enum Settled<T> {
    Done(T),
    Rejected(ClientError),
    Unknown(ClientError),
}

fn settle<T>(result: Result<T, ClientError>) -> Settled<T> {
    match result {
        Ok(value) => Settled::Done(value),
        Err(error) if error.outcome_unknown() => Settled::Unknown(error),
        Err(error) => Settled::Rejected(error),
    }
}

/// Settings → Vault.
#[module]
pub struct SettingsVault;

#[module]
impl SettingsVault {
    /// Opens the pane: it loads the entries, and reads them again while it shows.
    pub fn open(_cx: &mut ModuleCx) -> Lease {
        forms::open(Pane::new)
    }

    /// The pane, live.
    pub fn state(pane: Lease, _cx: &mut ModuleCx) -> Result<Memo<VaultState>, String> {
        forms::state(pane, Pane::state)
    }

    /// Narrows the list to entries whose title, slug, website or a field
    /// name holds `query`. Revealed values hide, and a reveal under way is
    /// dropped.
    pub fn set_query(pane: Lease, query: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if pane.query.get_untracked() != query {
            pane.phase
                .update(|phase| *phase = std::mem::replace(phase, Phase::Browsing).searched());
            pane.query.set(query);
        }
        Ok(())
    }

    /// Reads the list again; it settles an unknown outcome, and hides
    /// revealed values.
    pub fn refresh(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if pane.phase.with_untracked(Phase::idle) {
            pane.phase.set(Phase::Browsing);
            pane.error.set(None);
        }
        pane.reload();
        Ok(())
    }

    /// Opens the editor for a new entry, or for entry `name`.
    pub fn edit(pane: Lease, name: Option<String>, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let original = match name {
            Some(name) => Some(
                pane.list
                    .load
                    .with_untracked(|load| {
                        load.items()
                            .and_then(|all| all.iter().find(|e| e.name == name).cloned())
                    })
                    .ok_or("This entry is no longer in the Vault.")?,
            ),
            None => None,
        };
        pane.begin(Phase::Editing { original });
        Ok(())
    }

    /// Closes the editor without saving.
    pub fn cancel(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if matches!(pane.phase.get_untracked(), Phase::Editing { .. }) {
            pane.phase.set(Phase::Browsing);
            pane.error.set(None);
        }
        Ok(())
    }

    /// Saves the editor's entry. `fields` are the rows as typed; a saved
    /// field left empty keeps its value, and one removed from the rows is
    /// deleted. Resolves true once saved; a refusal keeps the editor open
    /// with why.
    pub async fn save(
        pane: Lease,
        name: String,
        description: String,
        website: String,
        fields: Vec<SecretValue>,
    ) -> Result<bool, String> {
        let pane = forms::get::<Pane>(pane)?;
        let Phase::Editing { original } = pane.phase.get_untracked() else {
            return Ok(false);
        };
        let taken = pane
            .list
            .load
            .with_untracked(|load| load.items().map(<[_]>::to_vec).unwrap_or_default());
        let save = match prepare(
            original.as_ref(),
            &taken,
            name,
            description,
            website,
            fields,
        ) {
            Ok(save) => save,
            Err(error) => {
                pane.error.set(Some(error));
                return Ok(false);
            }
        };
        let client = session::current()?.client.clone();
        pane.phase.set(Phase::Saving {
            original: original.clone(),
        });
        pane.error.set(None);
        let result = match save {
            Save::Create(name, secret) => client
                .create_secret(name, secret)
                .await
                .map(|saved| saved.not_redacted),
            Save::Patch(name, patch, short) => {
                client.patch_secret(name, patch).await.map(|_| short)
            }
        };
        if !matches!(pane.phase.try_get(), Some(Phase::Saving { .. })) {
            return Ok(false);
        }
        Ok(match settle(result) {
            Settled::Done(short) => {
                pane.phase.try_set(Phase::Browsing);
                pane.notice.try_set(Some(saved_notice(&short)));
                pane.reload();
                true
            }
            Settled::Unknown(error) => {
                pane.phase.try_set(Phase::Unconfirmed(SAVE_UNKNOWN));
                pane.error.try_set(Some(error.to_string()));
                true
            }
            Settled::Rejected(error) => {
                pane.phase.try_set(Phase::Editing { original });
                pane.error.try_set(Some(error.to_string()));
                false
            }
        })
    }

    /// Reveals entry `name`'s values, once the owner confirmed; they show
    /// until hidden, another action, or the pane closing.
    pub fn reveal(pane: Lease, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let client = session::current()?.client.clone();
        let attempt = REVEALS.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        if !pane.begin(Phase::Revealing {
            name: name.clone(),
            attempt,
        }) {
            return Ok(());
        }
        let (phase, error) = (pane.phase, pane.error);
        pane.owner.run(|| {
            spawn(async move {
                let result = client.reveal_secret(name.clone()).await;
                if !phase
                    .try_get()
                    .is_some_and(|now| now.awaits_reveal(&name, attempt))
                {
                    return;
                }
                match result {
                    Ok(revealed) => {
                        phase.try_set(Phase::Revealed {
                            name,
                            env: revealed.env,
                        });
                    }
                    Err(err) => {
                        phase.try_set(Phase::Browsing);
                        error.try_set(Some(err.to_string()));
                    }
                }
            });
        });
        Ok(())
    }

    /// Hides revealed values.
    pub fn hide(pane: Lease, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        if matches!(pane.phase.get_untracked(), Phase::Revealed { .. }) {
            pane.phase.set(Phase::Browsing);
        }
        Ok(())
    }

    /// Deletes entry `name` for every bot, once the owner confirmed. A
    /// deletion whose answer is lost counts as done once the list no
    /// longer has it.
    pub fn delete(pane: Lease, name: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let pane = forms::get::<Pane>(pane)?;
        let client = session::current()?.client.clone();
        if !pane.begin(Phase::Deleting(name.clone())) {
            return Ok(());
        }
        let (phase, error, notice, list) = (pane.phase, pane.error, pane.notice, pane.list.clone());
        session::spawn_held(async move {
            let listed = client.clone();
            let wanted = name.clone();
            let result = remove_reconciled(client.delete_secret(name.clone()), async move {
                listed
                    .vault()
                    .await
                    .map(|all| all.iter().any(|e| e.name == wanted))
            })
            .await;
            if phase.try_get() != Some(Phase::Deleting(name.clone())) {
                return;
            }
            match settle(result) {
                Settled::Done(()) => {
                    phase.try_set(Phase::Browsing);
                    notice.try_set(Some("Deleted from the Vault.".into()));
                    list.edit(|all| all.retain(|e| e.name != name));
                }
                Settled::Unknown(err) => {
                    phase.try_set(Phase::Unconfirmed(DELETE_UNKNOWN));
                    error.try_set(Some(err.to_string()));
                }
                Settled::Rejected(err) => {
                    phase.try_set(Phase::Browsing);
                    error.try_set(Some(err.to_string()));
                }
            }
        });
        Ok(())
    }

    /// Closes the pane; revealed values go with it.
    pub fn close(pane: Lease, _cx: &mut ModuleCx) {
        forms::close(pane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> VaultEntry {
        VaultEntry {
            name: "x_login".into(),
            description: "X, @owner".into(),
            website: Some("x.com".into()),
            env: vec!["PASSWORD".into(), "TOTP_SECRET".into()],
            updated_at: "2026-12-09T10:00:00Z".parse().unwrap(),
            last_used: None,
        }
    }

    fn value(name: &str, value: &str) -> SecretValue {
        SecretValue {
            name: name.into(),
            value: value.into(),
        }
    }

    #[test]
    fn a_row_shows_its_values_only_while_revealed() {
        let now = chrono::Utc::now();
        let hidden = row(&entry(), &Phase::Browsing, now);
        assert_eq!(hidden.title, "X, @owner");
        assert_eq!(hidden.detail, "PASSWORD, TOTP_SECRET · x_login · x.com");
        assert_eq!(hidden.last_used, "Never used");
        assert_eq!(hidden.revealed, None);
        let revealed = Phase::Revealed {
            name: "x_login".into(),
            env: BTreeMap::from([("PASSWORD".to_owned(), "hunter22".to_owned())]),
        };
        let shown = row(&entry(), &revealed, now);
        assert_eq!(
            shown.revealed,
            Some(vec![VaultValue {
                name: "PASSWORD".into(),
                value: "hunter22".into()
            }])
        );
        assert_eq!(shown.updated.as_deref(), Some("Updated Dec 9, 2026"));
        assert!(!format!("{revealed:?}").contains("hunter22"));
    }

    #[test]
    fn a_search_hides_revealed_values_and_drops_a_reveal_under_way() {
        let revealed = Phase::Revealed {
            name: "x_login".into(),
            env: BTreeMap::from([("PASSWORD".to_owned(), "hunter22".to_owned())]),
        };
        assert_eq!(revealed.searched(), Phase::Browsing);
        let revealing = Phase::Revealing {
            name: "x_login".into(),
            attempt: 4,
        };
        assert!(revealing.awaits_reveal("x_login", 4));
        let searched = revealing.searched();
        assert_eq!(searched, Phase::Browsing);
        // Its late answer lands nowhere, nor on a later reveal of the entry.
        assert!(!searched.awaits_reveal("x_login", 4));
        let again = Phase::Revealing {
            name: "x_login".into(),
            attempt: 5,
        };
        assert!(!again.awaits_reveal("x_login", 4));
        assert!(!again.awaits_reveal("other", 5));
        // Rejected: the editor and an action under way stay as they are.
        let editing = Phase::Editing { original: None };
        assert_eq!(editing.clone().searched(), editing);
        let deleting = Phase::Deleting("x_login".into());
        assert_eq!(deleting.clone().searched(), deleting);
        assert_eq!(
            Phase::Unconfirmed(SAVE_UNKNOWN).searched(),
            Phase::Unconfirmed(SAVE_UNKNOWN)
        );
    }

    #[test]
    fn a_new_entry_needs_a_free_valid_slug_and_every_value() {
        let taken = [entry()];
        let new = |name: &str, fields| {
            prepare(
                None,
                &taken,
                name.into(),
                String::new(),
                String::new(),
                fields,
            )
        };
        assert!(matches!(
            new("x_login", vec![value("PASSWORD", "hunter22")]),
            Err(e) if e.starts_with("That slug already exists")
        ));
        assert!(matches!(
            new("X", vec![value("PASSWORD", "hunter22")]),
            Err(e) if e.starts_with("Use a slug")
        ));
        assert_eq!(
            new("github", vec![value("PASSWORD", "")]).err().as_deref(),
            Some("Fill in PASSWORD first.")
        );
        assert!(matches!(
            new("github", vec![value("PATH", "x")]),
            Err(e) if e.starts_with("Use field names")
        ));
        let Ok(Save::Create(name, secret)) = new("github", vec![value("TOKEN", "abc")]) else {
            panic!("a valid entry");
        };
        assert_eq!(name, "github");
        assert_eq!(secret.env["TOKEN"], "abc");
    }

    #[test]
    fn an_edit_keeps_empty_saved_fields_and_drops_removed_ones() {
        let old = entry();
        let Ok(Save::Patch(name, patch, short)) = prepare(
            Some(&old),
            &[],
            "ignored".into(),
            "X".into(),
            "x.com".into(),
            vec![value("PASSWORD", ""), value("PIN", "123")],
        ) else {
            panic!("a valid edit");
        };
        assert_eq!(name, "x_login");
        assert_eq!(patch.set, BTreeMap::from([("PIN".into(), "123".into())]));
        assert_eq!(patch.remove, ["TOTP_SECRET"]);
        assert_eq!(short, ["PIN"]);
        assert_eq!(
            saved_notice(&short),
            "Saved. These fields have values shorter than 4 bytes and cannot be redacted from output: PIN."
        );
        assert_eq!(saved_notice(&[]), "Saved in the Vault.");
    }

    #[test]
    fn an_unknown_outcome_says_so_and_blocks_nothing_but_says_check_first() {
        assert_eq!(
            problem(
                &Phase::Unconfirmed(SAVE_UNKNOWN),
                Some("Server error.".into()),
                None
            )
            .as_deref(),
            Some(
                "Server error. The server may have saved this entry. Refresh the Vault to check before making changes."
            )
        );
        assert!(Phase::Unconfirmed(SAVE_UNKNOWN).idle());
        assert!(!Phase::Saving { original: None }.idle());
        assert!(!Phase::Deleting("x".into()).idle());
    }

    #[test]
    fn the_editor_opens_with_the_entry_or_one_blank_field() {
        let new = editor(&Phase::Editing { original: None }).unwrap();
        assert_eq!(new.title, "Add entry");
        assert_eq!(new.fields, vec![VaultField::default()]);
        let edit = editor(&Phase::Saving {
            original: Some(entry()),
        })
        .unwrap();
        assert_eq!(edit.title, "Edit entry");
        assert_eq!(edit.save_label, "Saving…");
        assert_eq!(edit.fields.len(), 2);
        assert!(edit.fields.iter().all(|f| f.stored));
        assert_eq!(editor(&Phase::Browsing), None);
    }
}

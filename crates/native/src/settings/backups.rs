//! Settings › Backups: the remote destination (an S3 bucket), testing it,
//! the remote schedule and retention, the local daily schedule, and both
//! histories. Read every 10 seconds, every 2 while a backup runs. Every
//! save carries the settings revision it was drafted from, so a repeat
//! after an unknown outcome is refused as a conflict rather than applied
//! twice. The wording follows the GPUI app's `connection/backups`.

use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Utc};
use else_client::api::{
    BackupDestinationInput, BackupSettingsInput, ClientError, LocalBackupSettingsInput,
};
use else_wire::backups::{
    BackupService, BackupSnapshot, LocalBackupSettings, LocalBackupStatus, RemoteBackupStatus,
};
use else_wire::maintenance::PauseReason;
use nsh_core::prelude::*;

use super::poll::{Loaded, Poll};
use crate::files::size_label;
use crate::scopes::{Lease, Registry as _, Scopes};
use crate::session;

/// A destination being drafted. The secret stays here, never in what TSX
/// reads, and goes with the draft.
#[derive(Clone, PartialEq)]
pub struct DestinationDraft {
    pub base_revision: i64,
    /// A test of exactly these fields passed; any change clears it.
    pub verified: bool,
    pub service: BackupService,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub access_key_id: String,
    pub secret: String,
    pub saved_secret: bool,
    pub path_style: bool,
}

impl std::fmt::Debug for DestinationDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DestinationDraft({}, {})", self.endpoint, self.bucket)
    }
}

impl DestinationDraft {
    pub fn of(snapshot: &BackupSnapshot) -> Self {
        let saved = snapshot.destination.as_ref();
        Self {
            base_revision: snapshot.revision,
            verified: false,
            service: saved.map_or(BackupService::R2, |d| d.service.clone()),
            endpoint: saved.map_or_else(String::new, |d| d.endpoint.clone()),
            region: saved.map_or_else(|| "auto".into(), |d| d.region.clone()),
            bucket: saved.map_or_else(String::new, |d| d.bucket.clone()),
            prefix: saved.map_or_else(String::new, |d| d.prefix.clone()),
            access_key_id: saved.map_or_else(String::new, |d| d.access_key_id.clone()),
            secret: String::new(),
            saved_secret: saved.is_some_and(|d| d.has_secret),
            path_style: saved.is_none_or(|d| d.path_style),
        }
    }

    pub fn input(&self) -> Result<BackupDestinationInput, String> {
        let destination = BackupDestinationInput {
            service: self.service.clone(),
            endpoint: self.endpoint.trim().into(),
            region: self.region.trim().into(),
            bucket: self.bucket.trim().into(),
            prefix: self.prefix.trim().into(),
            access_key_id: self.access_key_id.trim().into(),
            path_style: self.path_style,
            secret_access_key: (!self.secret.is_empty()).then(|| self.secret.clone()),
        };
        if destination.endpoint.is_empty()
            || destination.bucket.is_empty()
            || destination.access_key_id.is_empty()
            || (!self.saved_secret && destination.secret_access_key.is_none())
        {
            return Err("Enter an endpoint, bucket, access key ID, and secret access key.".into());
        }
        Ok(destination)
    }
}

/// The remote schedule and retention being drafted, as typed.
#[derive(Debug, Clone, PartialEq)]
pub struct PolicyDraft {
    pub base_revision: i64,
    pub hours: String,
    pub keep: String,
}

impl PolicyDraft {
    pub fn of(snapshot: &BackupSnapshot) -> Self {
        let hours = snapshot.interval_secs as f64 / 3600.;
        Self {
            base_revision: snapshot.revision,
            hours: if hours.fract() == 0. {
                format!("{hours:.0}")
            } else {
                format!("{hours}")
            },
            keep: snapshot.keep.to_string(),
        }
    }

    /// The interval in seconds and the copies to keep.
    pub fn values(&self) -> Result<(u64, usize), String> {
        let hours: f64 = self.hours.trim().parse().map_err(|_| {
            "Enter a backup interval in hours. Use 0 for manual backups.".to_owned()
        })?;
        if !hours.is_finite()
            || !(0. ..=720.).contains(&hours)
            || (hours > 0. && hours * 3600. < 60.)
        {
            return Err(
                "Use 0 for manual backups, or an interval from 1 minute to 30 days.".into(),
            );
        }
        let keep: usize = self
            .keep
            .trim()
            .parse()
            .map_err(|_| "Enter a whole number of backups to keep.".to_owned())?;
        if !(1..=1000).contains(&keep) {
            return Err("Keep between 1 and 1,000 backups.".into());
        }
        Ok(((hours * 3600.).round() as u64, keep))
    }
}

/// The open editor of the remote settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Editor {
    #[default]
    Closed,
    Destination(DestinationDraft),
    Policy(PolicyDraft),
}

/// The local schedule as drafted.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalDraft {
    pub base_revision: i64,
    pub enabled: bool,
    pub time: String,
    pub keep: String,
}

impl LocalDraft {
    pub fn of(revision: i64, local: &LocalBackupSettings) -> Self {
        Self {
            base_revision: revision,
            enabled: local.enabled,
            time: local.time.clone(),
            keep: local.keep.to_string(),
        }
    }

    pub fn dirty(&self, local: &LocalBackupSettings) -> bool {
        self.enabled != local.enabled
            || self.time.trim() != local.time
            || self.keep.trim() != local.keep.to_string()
    }

    pub fn input(&self) -> Result<LocalBackupSettingsInput, String> {
        let time = self.time.trim();
        let valid = time.len() == 5
            && time.as_bytes()[2] == b':'
            && time
                .bytes()
                .enumerate()
                .all(|(i, c)| i == 2 || c.is_ascii_digit())
            && time[..2].parse::<u8>().is_ok_and(|hour| hour < 24)
            && time[3..].parse::<u8>().is_ok_and(|minute| minute < 60);
        if !valid {
            return Err("Enter a daily backup time in 24-hour HH:MM format.".into());
        }
        let keep = self
            .keep
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|keep| (1..=1000).contains(keep))
            .ok_or("Keep between 1 and 1,000 local backups.")?;
        Ok(LocalBackupSettingsInput {
            expected_revision: self.base_revision,
            enabled: self.enabled,
            time: time.into(),
            keep,
        })
    }
}

/// What the pane is doing, and how its last action ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Activity {
    #[default]
    Idle,
    Testing,
    Saving,
    SavingLocal,
    Starting,
    /// It went through; what to tell the owner.
    Done(String),
    Failed(String),
    /// It may or may not have gone through.
    Unconfirmed(String),
}

impl Activity {
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Testing | Self::Saving | Self::SavingLocal | Self::Starting
        )
    }
}

/// The pane's own state besides the report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Work {
    pub editor: Editor,
    pub local: Option<LocalDraft>,
    pub activity: Activity,
}

impl Work {
    fn local_dirty(&self, snapshot: Option<&BackupSnapshot>) -> bool {
        match (&self.local, snapshot.and_then(|s| s.local.as_ref())) {
            (Some(draft), Some(local)) => draft.dirty(local),
            _ => false,
        }
    }

    /// Whether an action may start: nothing running and no unsaved schedule.
    fn editable(&self, snapshot: Option<&BackupSnapshot>) -> bool {
        !self.activity.busy() && !self.local_dirty(snapshot)
    }

    /// A new report: the schedule draft follows it unless the owner has
    /// edits to keep.
    pub fn follow(&mut self, snapshot: &BackupSnapshot) {
        let Some(local) = &snapshot.local else {
            self.local = None;
            return;
        };
        let keep = self
            .local
            .as_ref()
            .is_some_and(|draft| draft.dirty(local) || draft.base_revision == snapshot.revision);
        if !keep {
            self.local = Some(LocalDraft::of(snapshot.revision, local));
        }
    }

    pub fn open_destination(&mut self, snapshot: &BackupSnapshot) {
        if self.editable(Some(snapshot)) {
            self.editor = Editor::Destination(DestinationDraft::of(snapshot));
            self.activity = Activity::Idle;
        }
    }

    pub fn open_policy(&mut self, snapshot: &BackupSnapshot) {
        if self.editable(Some(snapshot)) {
            self.editor = Editor::Policy(PolicyDraft::of(snapshot));
            self.activity = Activity::Idle;
        }
    }

    pub fn cancel(&mut self) {
        if !self.activity.busy() {
            self.editor = Editor::Closed;
            self.activity = Activity::Idle;
        }
    }

    /// Changes a field of the open editor or the schedule.
    pub fn edit(&mut self, field: &str, value: &str) {
        if self.activity.busy() {
            return;
        }
        match (&mut self.editor, field) {
            (Editor::Destination(d), "service") => {
                d.service = match value {
                    "s3" => BackupService::S3,
                    "compatible" => BackupService::Compatible,
                    _ => BackupService::R2,
                };
                d.verified = false;
            }
            (Editor::Destination(d), "endpoint") => {
                (d.endpoint, d.verified) = (value.into(), false)
            }
            (Editor::Destination(d), "region") => (d.region, d.verified) = (value.into(), false),
            (Editor::Destination(d), "bucket") => (d.bucket, d.verified) = (value.into(), false),
            (Editor::Destination(d), "prefix") => (d.prefix, d.verified) = (value.into(), false),
            (Editor::Destination(d), "accessKeyId") => {
                (d.access_key_id, d.verified) = (value.into(), false)
            }
            (Editor::Destination(d), "secret") => (d.secret, d.verified) = (value.into(), false),
            (Editor::Destination(d), "pathStyle") => {
                (d.path_style, d.verified) = (value == "true", false)
            }
            (Editor::Policy(p), "hours") => p.hours = value.into(),
            (Editor::Policy(p), "keep") => p.keep = value.into(),
            (_, "localEnabled") => {
                if let Some(local) = &mut self.local {
                    local.enabled = value == "true";
                }
            }
            (_, "localTime") => {
                if let Some(local) = &mut self.local {
                    local.time = value.into();
                }
            }
            (_, "localKeep") => {
                if let Some(local) = &mut self.local {
                    local.keep = value.into();
                }
            }
            _ => return,
        }
        if matches!(self.activity, Activity::Failed(_) | Activity::Done(_)) {
            self.activity = Activity::Idle;
        }
    }

    /// Starts testing the drafted destination; its revision and input.
    pub fn begin_test(
        &mut self,
        snapshot: &BackupSnapshot,
    ) -> Option<(i64, BackupDestinationInput)> {
        if !self.editable(Some(snapshot)) {
            return None;
        }
        let Editor::Destination(draft) = &self.editor else {
            return None;
        };
        match draft.input() {
            Ok(input) => {
                let revision = draft.base_revision;
                self.activity = Activity::Testing;
                Some((revision, input))
            }
            Err(error) => {
                self.activity = Activity::Failed(error);
                None
            }
        }
    }

    pub fn tested(&mut self, result: Result<String, String>) {
        if self.activity != Activity::Testing {
            return;
        }
        match result {
            Ok(message) => {
                if let Editor::Destination(draft) = &mut self.editor {
                    draft.verified = true;
                }
                self.activity = Activity::Done(message);
            }
            Err(error) => self.activity = Activity::Failed(error),
        }
    }

    /// Starts saving the open editor, or the remote toggle when `enabled`
    /// is given; the settings to send.
    pub fn begin_save(
        &mut self,
        snapshot: &BackupSnapshot,
        enabled: Option<bool>,
    ) -> Option<BackupSettingsInput> {
        if !self.editable(Some(snapshot)) {
            return None;
        }
        let mut settings = BackupSettingsInput::from(snapshot);
        let result = match (&self.editor, enabled) {
            (Editor::Closed, Some(enabled)) => {
                settings.enabled = enabled;
                Ok(())
            }
            (Editor::Destination(draft), None) if draft.verified => {
                settings.expected_revision = draft.base_revision;
                draft
                    .input()
                    .map(|destination| settings.destination = Some(destination))
            }
            (Editor::Destination(_), None) => {
                Err("Test this destination before saving.".to_owned())
            }
            (Editor::Policy(draft), None) => {
                settings.expected_revision = draft.base_revision;
                draft.values().map(|(interval, keep)| {
                    settings.interval_secs = interval;
                    settings.keep = keep;
                })
            }
            _ => return None,
        };
        match result {
            Ok(()) => {
                self.activity = Activity::Saving;
                Some(settings)
            }
            Err(error) => {
                self.activity = Activity::Failed(error);
                None
            }
        }
    }

    pub fn saved(&mut self, result: Result<(), Outcome>) {
        if self.activity != Activity::Saving {
            return;
        }
        self.activity = match result {
            Ok(()) => {
                self.editor = Editor::Closed;
                Activity::Done("Backup settings saved.".into())
            }
            Err(Outcome::Unknown(error)) => Activity::Unconfirmed(format!(
                "Couldn't confirm the save. {error} Saving again is safe: it is refused if the first one went through."
            )),
            Err(Outcome::Failed(error)) => Activity::Failed(format!(
                "{error} Your edits have been kept. Cancel and reopen the editor to reload saved settings."
            )),
        };
    }

    pub fn begin_save_local(
        &mut self,
        snapshot: &BackupSnapshot,
    ) -> Option<LocalBackupSettingsInput> {
        if self.activity.busy() || self.editor != Editor::Closed {
            return None;
        }
        if snapshot
            .local
            .as_ref()
            .is_none_or(|local| local.managed_by_env)
        {
            return None;
        }
        match self.local.as_ref()?.input() {
            Ok(input) => {
                self.activity = Activity::SavingLocal;
                Some(input)
            }
            Err(error) => {
                self.activity = Activity::Failed(error);
                None
            }
        }
    }

    pub fn saved_local(&mut self, result: Result<(), Outcome>) {
        if self.activity != Activity::SavingLocal {
            return;
        }
        self.activity = match result {
            Ok(()) => {
                self.local = None;
                Activity::Done("Local backup schedule saved.".into())
            }
            Err(Outcome::Unknown(error)) => Activity::Unconfirmed(format!(
                "Couldn't confirm the save. {error} Saving again is safe: it is refused if the first one went through."
            )),
            Err(Outcome::Failed(error)) => Activity::Failed(format!(
                "{error} Your edits have been kept. Cancel to reload the saved schedule."
            )),
        };
    }

    /// Back to the saved schedule.
    pub fn cancel_local(&mut self, snapshot: &BackupSnapshot) {
        if self.activity.busy() {
            return;
        }
        if let Some(local) = &snapshot.local {
            self.local = Some(LocalDraft::of(snapshot.revision, local));
            self.activity = Activity::Idle;
        }
    }

    pub fn begin_run(&mut self, snapshot: &BackupSnapshot) -> bool {
        if !self.editable(Some(snapshot)) {
            return false;
        }
        self.activity = Activity::Starting;
        true
    }

    pub fn ran(&mut self, result: Result<(), Outcome>) {
        if self.activity != Activity::Starting {
            return;
        }
        self.activity = match result {
            Ok(()) => {
                Activity::Done("Backup started. You can leave settings while it runs.".into())
            }
            Err(Outcome::Unknown(error)) => Activity::Unconfirmed(format!(
                "Couldn't confirm the backup started. {error} The list shows it once it runs."
            )),
            Err(Outcome::Failed(error)) => Activity::Failed(error),
        };
    }
}

/// How a request failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Unknown(String),
    Failed(String),
}

impl From<ClientError> for Outcome {
    fn from(error: ClientError) -> Self {
        let message = session::redact_keys(error.to_string());
        if error.outcome_unknown() {
            Self::Unknown(message)
        } else {
            Self::Failed(message)
        }
    }
}

fn interval(seconds: u64) -> String {
    match seconds {
        0 => "Manual only".into(),
        s if s % 86_400 == 0 => format!(
            "Every {} day{}",
            s / 86_400,
            if s == 86_400 { "" } else { "s" }
        ),
        s if s % 3600 == 0 => format!("Every {} hours", s / 3600),
        s if s % 60 == 0 => format!("Every {} minutes", s / 60),
        s => format!("Every {s} seconds"),
    }
}

/// An instant on the server's wall clock, by the offset it reported.
fn server_time(value: &str, offset: i32, format: &str) -> String {
    match DateTime::parse_from_rfc3339(value) {
        Ok(at) => at
            .with_timezone(
                &FixedOffset::east_opt(offset).unwrap_or(FixedOffset::east_opt(0).expect("UTC")),
            )
            .format(format)
            .to_string(),
        Err(_) => value.into(),
    }
}

fn timestamp(value: &str) -> String {
    DateTime::parse_from_rfc3339(value)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.to_owned())
}

fn next_backup(snapshot: &BackupSnapshot, now: DateTime<Utc>) -> String {
    if snapshot.running {
        return "In progress".into();
    }
    if !snapshot.enabled {
        return "Paused".into();
    }
    if snapshot.interval_secs == 0 {
        return "Manual".into();
    }
    match snapshot
        .next_backup_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
    {
        Some(at) => {
            let remaining = at.signed_duration_since(now).num_seconds();
            if remaining <= 0 {
                "Due now".into()
            } else if remaining < 3600 {
                format!("In {} min", (remaining + 59) / 60)
            } else {
                format!("In {}h", (remaining + 3599) / 3600)
            }
        }
        None => "Not scheduled".into(),
    }
}

fn duration(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, seconds % 3600 / 60)
    }
}

pub fn countdown(seconds: i64) -> String {
    let minutes = (seconds.max(0) as u64).div_ceil(60);
    match minutes {
        0 => "Due now".into(),
        1..60 => format!("In {minutes} min"),
        _ => format!("In {}h {}m", minutes / 60, minutes % 60),
    }
}

/// A figure with its label and the line under it.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Metric {
    pub label: String,
    pub value: String,
    pub detail: String,
}

/// A backup in a history.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct Run {
    pub at: String,
    pub size: String,
    pub result: String,
    /// `"success"`, `"warning"`, `"danger"` or `"muted"`.
    pub tone: String,
    pub error: Option<String>,
    /// Local runs: how long it took, and the work it paused.
    pub took: Option<String>,
    pub paused: Option<String>,
}

/// The drafted destination, without its secret.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct DestinationForm {
    /// `"r2"`, `"s3"` or `"compatible"`.
    pub service: String,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub access_key_id: String,
    /// A secret is typed (never what it is).
    pub secret_typed: bool,
    pub saved_secret: bool,
    pub secret_note: String,
    pub path_style: bool,
    pub verified: bool,
}

/// The drafted remote policy.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct PolicyForm {
    pub hours: String,
    pub keep: String,
    pub estimate: Option<String>,
}

/// The local schedule.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct LocalPane {
    /// `Indian/Reunion · server time 12:14`.
    pub clock: String,
    pub metrics: Vec<Metric>,
    pub managed: bool,
    pub enabled: bool,
    pub time: String,
    pub keep: String,
    pub dirty: bool,
    pub runs: Vec<Run>,
}

/// The pane.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct BackupsState {
    /// `"loading"`, `"failed"` or `"ready"`.
    pub view: String,
    /// Why the last read failed.
    pub error: Option<String>,
    /// `Remote backups enabled`, `No remote destination`…
    pub status: String,
    /// `"success"`, `"warning"` or `"muted"`.
    pub tone: String,
    pub unavailable: Option<String>,
    pub last_error: Option<String>,
    pub running: bool,
    pub can_run: bool,
    pub run_label: String,
    pub has_destination: bool,
    /// `Cloudflare R2 · my-bucket/else`.
    pub destination: Option<String>,
    pub destination_endpoint: Option<String>,
    pub enabled: bool,
    pub can_toggle: bool,
    pub metrics: Vec<Metric>,
    pub policy: String,
    pub policy_detail: String,
    pub estimate: Option<Metric>,
    pub runs: Vec<Run>,
    /// `"closed"`, `"destination"` or `"policy"`.
    pub editor: String,
    pub destination_form: Option<DestinationForm>,
    pub policy_form: Option<PolicyForm>,
    pub local: Option<LocalPane>,
    pub busy: bool,
    pub testing: bool,
    pub saving: bool,
    pub feedback: Option<String>,
    pub problem: Option<String>,
    /// The problem is an unknown outcome.
    pub unconfirmed: bool,
}

fn local_pane(
    snapshot: &BackupSnapshot,
    local: &LocalBackupSettings,
    draft: Option<&LocalDraft>,
    now: DateTime<Utc>,
) -> LocalPane {
    let stamp = |value: &str| server_time(value, local.utc_offset_secs, "%b %-d, %H:%M");
    let running = snapshot
        .pause
        .as_ref()
        .is_some_and(|pause| pause.reason == PauseReason::Backup);
    let next = local
        .next_at
        .as_deref()
        .map(stamp)
        .unwrap_or_else(|| "Not scheduled".into());
    let next_detail = local
        .next_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| countdown(at.signed_duration_since(now).num_seconds()))
        .filter(|_| !running)
        .unwrap_or_else(|| {
            if running {
                "Running now".into()
            } else if local.enabled {
                local.timezone.clone()
            } else {
                "Automatic backups off".into()
            }
        });
    let latest = local.recent.iter().find(|run| {
        matches!(
            run.status,
            LocalBackupStatus::Completed | LocalBackupStatus::Partial
        )
    });
    let last_detail = latest
        .map(|run| {
            let size = run
                .bytes
                .map(size_label)
                .unwrap_or_else(|| "Size unknown".into());
            run.took_secs
                .map(|seconds| format!("{size} · took {}", duration(seconds)))
                .unwrap_or(size)
        })
        .unwrap_or_else(|| "After your first local backup".into());
    let disk = match local.free_bytes {
        Some(free) => format!(
            "{} on disk · {} free",
            size_label(local.bytes),
            size_label(free)
        ),
        None => format!("{} on disk · free space unknown", size_label(local.bytes)),
    };
    let now_text = server_time(&now.to_rfc3339(), local.utc_offset_secs, "%H:%M");
    LocalPane {
        clock: format!("{} · server time {now_text}", local.timezone),
        metrics: vec![
            Metric {
                label: "Next backup".into(),
                value: if running { "In progress".into() } else { next },
                detail: next_detail,
            },
            Metric {
                label: "Last backup".into(),
                value: latest
                    .map(|run| stamp(run.finished_at.as_deref().unwrap_or(&run.started_at)))
                    .unwrap_or_else(|| "None yet".into()),
                detail: last_detail,
            },
            Metric {
                label: "Local copies".into(),
                value: format!("{} of {}", local.copies, local.keep),
                detail: disk,
            },
        ],
        managed: local.managed_by_env,
        enabled: draft.map_or(local.enabled, |d| d.enabled),
        time: draft.map_or_else(|| local.time.clone(), |d| d.time.clone()),
        keep: draft.map_or_else(|| local.keep.to_string(), |d| d.keep.clone()),
        dirty: draft.is_some_and(|d| d.dirty(local)),
        runs: local
            .recent
            .iter()
            .map(|run| {
                let (result, tone) = match run.status {
                    LocalBackupStatus::Running => ("Running", "warning"),
                    LocalBackupStatus::Completed => ("Complete", "success"),
                    LocalBackupStatus::Partial => ("Partial", "warning"),
                    LocalBackupStatus::Failed => ("Failed", "danger"),
                    LocalBackupStatus::Unknown => ("Unknown", "muted"),
                };
                Run {
                    at: stamp(&run.started_at),
                    size: run.bytes.map(size_label).unwrap_or_else(|| "—".into()),
                    result: result.into(),
                    tone: tone.into(),
                    error: run.error.clone(),
                    took: run.took_secs.map(duration),
                    paused: run.paused_secs.map(duration),
                }
            })
            .collect(),
    }
}

pub fn state(loaded: &Loaded<BackupSnapshot>, work: &Work, now: DateTime<Utc>) -> BackupsState {
    let error = loaded.error().map(str::to_owned);
    let Some(snapshot) = loaded.value() else {
        return BackupsState {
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
    let has_destination = snapshot.destination.is_some();
    let unavailable = snapshot.unavailable_reason.is_some();
    let status = if snapshot.running {
        "Backing up workspace…"
    } else if snapshot.last_error.is_some() {
        "Backup needs attention"
    } else if !has_destination {
        "No remote destination"
    } else if !snapshot.enabled {
        "Automatic backups paused"
    } else if snapshot.interval_secs == 0 {
        "Manual backups enabled"
    } else {
        "Remote backups enabled"
    };
    let tone = if snapshot.last_error.is_some() || unavailable {
        "warning"
    } else if has_destination && snapshot.enabled {
        "success"
    } else {
        "muted"
    };
    let editable = work.editable(Some(snapshot));
    let latest = snapshot.recent.first();
    let (problem, unconfirmed, feedback) = match &work.activity {
        Activity::Failed(error) => (Some(error.clone()), false, None),
        Activity::Unconfirmed(error) => (Some(error.clone()), true, None),
        Activity::Done(message) => (None, false, Some(message.clone())),
        _ => (None, false, None),
    };
    BackupsState {
        view: "ready".into(),
        error,
        status: status.into(),
        tone: tone.into(),
        unavailable: snapshot.unavailable_reason.clone(),
        last_error: snapshot.last_error.clone(),
        running: snapshot.running,
        can_run: editable && has_destination && !unavailable && !snapshot.running,
        run_label: if snapshot.running || work.activity == Activity::Starting {
            "Backing up…".into()
        } else {
            "Back up now".into()
        },
        has_destination,
        destination: snapshot.destination.as_ref().map(|d| {
            let path = if d.prefix.is_empty() {
                d.bucket.clone()
            } else {
                format!("{}/{}", d.bucket, d.prefix)
            };
            format!("{} · {path}", d.service.label())
        }),
        destination_endpoint: snapshot.destination.as_ref().map(|d| d.endpoint.clone()),
        enabled: snapshot.enabled,
        can_toggle: editable && work.editor == Editor::Closed && has_destination,
        metrics: vec![
            Metric {
                label: "Next backup".into(),
                value: next_backup(snapshot, now),
                detail: interval(snapshot.interval_secs),
            },
            Metric {
                label: "Uploaded last run".into(),
                value: latest
                    .and_then(|run| run.uploaded_bytes.or(run.bytes))
                    .map(size_label)
                    .unwrap_or_else(|| "None yet".into()),
                detail: latest
                    .and_then(|run| run.finished_at.as_deref())
                    .map(timestamp)
                    .unwrap_or_else(|| "After your first remote backup".into()),
            },
            Metric {
                label: "Remote copies".into(),
                value: format!("{} copies", snapshot.remote_count),
                detail: format!(
                    "Keep target {} · {} in the bucket",
                    snapshot.keep,
                    size_label(snapshot.remote_bytes)
                ),
            },
        ],
        policy: interval(snapshot.interval_secs),
        policy_detail: format!("Keep the newest {} complete remote backups", snapshot.keep),
        estimate: Some(Metric {
            label: "Estimated first upload".into(),
            value: snapshot
                .estimate
                .as_ref()
                .map(|e| size_label(e.bytes))
                .unwrap_or_else(|| "Not available yet".into()),
            detail: snapshot.estimate.as_ref().map(|e| e.basis.clone()).unwrap_or_default(),
        }),
        runs: snapshot
            .recent
            .iter()
            .take(5)
            .map(|run| {
                let result = match run.remote_status {
                    Some(RemoteBackupStatus::Completed) => "Verified",
                    Some(RemoteBackupStatus::Failed) => "Upload failed",
                    Some(RemoteBackupStatus::Retired) => "Removed by retention",
                    Some(RemoteBackupStatus::Unknown) => "Upload pending",
                    None if run.local_status == LocalBackupStatus::Failed => "Capture failed",
                    None if run.local_status == LocalBackupStatus::Running => "Capturing…",
                    None => "Local copy only",
                };
                Run {
                    at: run.finished_at.as_deref().map(timestamp).unwrap_or_else(|| run.set_id.clone()),
                    size: match (run.uploaded_bytes, run.bytes) {
                        (Some(uploaded), _) => format!("{} uploaded", size_label(uploaded)),
                        (None, Some(size)) => size_label(size),
                        (None, None) => "Size pending".into(),
                    },
                    result: result.into(),
                    tone: if run.remote_status == Some(RemoteBackupStatus::Completed) {
                        "success"
                    } else {
                        "muted"
                    }
                    .into(),
                    error: run.error.clone(),
                    took: None,
                    paused: None,
                }
            })
            .collect(),
        editor: match work.editor {
            Editor::Closed => "closed",
            Editor::Destination(_) => "destination",
            Editor::Policy(_) => "policy",
        }
        .into(),
        destination_form: match &work.editor {
            Editor::Destination(d) => Some(DestinationForm {
                service: match d.service {
                    BackupService::S3 => "s3",
                    BackupService::Compatible => "compatible",
                    _ => "r2",
                }
                .into(),
                endpoint: d.endpoint.clone(),
                region: d.region.clone(),
                bucket: d.bucket.clone(),
                prefix: d.prefix.clone(),
                access_key_id: d.access_key_id.clone(),
                secret_typed: !d.secret.is_empty(),
                saved_secret: d.saved_secret,
                secret_note: if d.saved_secret {
                    "Leave the secret blank to keep the saved key. A new key replaces it only after saving."
                } else {
                    "Credentials are encrypted on the workspace server."
                }
                .into(),
                path_style: d.path_style,
                verified: d.verified,
            }),
            _ => None,
        },
        policy_form: match &work.editor {
            Editor::Policy(p) => Some(PolicyForm {
                hours: p.hours.clone(),
                keep: p.keep.clone(),
                estimate: snapshot.estimate.as_ref().map(|e| {
                    let keep = p.keep.trim();
                    format!(
                        "The first upload is about {}. Later backups add only what changed, so {keep} copies store far less than {keep} full copies.",
                        size_label(e.bytes)
                    )
                }),
            }),
            _ => None,
        },
        local: snapshot
            .local
            .as_ref()
            .map(|local| local_pane(snapshot, local, work.local.as_ref(), now)),
        busy: work.activity.busy(),
        testing: work.activity == Activity::Testing,
        saving: matches!(work.activity, Activity::Saving | Activity::SavingLocal),
        feedback,
        problem,
        unconfirmed,
    }
}

struct Open {
    poll: Rc<Poll<BackupSnapshot>>,
    work: Signal<Work>,
    owner: Owner,
}

thread_local! {
    static OPEN: Scopes<(), Rc<Open>> = Scopes::new("The Backups pane is closed.");
}

/// Closes the pane, as a switch of servers does.
pub(crate) fn close_all() {
    OPEN.close_all();
}

async fn fetch() -> Result<BackupSnapshot, String> {
    let client = session::current()?.client.clone();
    client.backups().await.map_err(|error| error.to_string())
}

fn pane() -> Result<Rc<Open>, String> {
    let scope = OPEN.get(&())?;
    Ok(Rc::clone(&**scope))
}

impl Open {
    fn snapshot(&self) -> Option<BackupSnapshot> {
        self.poll
            .loaded
            .with_untracked(|loaded| loaded.value().cloned())
    }

    fn work<R>(&self, f: impl FnOnce(&mut Work) -> R) -> Option<R> {
        let mut result = None;
        session::try_update(self.work, |work| result = Some(f(work)));
        result
    }

    /// A snapshot an action returned lands ahead of any read under way.
    fn land(&self, snapshot: BackupSnapshot) {
        self.work(|work| work.follow(&snapshot));
        self.poll.replace(snapshot);
    }

    fn run(&self, future: impl std::future::Future<Output = ()> + 'static) {
        self.owner.run(|| drop(spawn(future)));
    }
}

/// Settings › Backups.
#[module]
pub struct BackupsPane;

#[module]
impl BackupsPane {
    /// Opens the pane: reads the backups now and again every 10 seconds
    /// (2 while one runs). The page's lease.
    pub fn open(_cx: &mut ModuleCx) -> Result<Lease, String> {
        session::current()?;
        OPEN.open((), || {
            let poll = Poll::new();
            let work = signal(Work::default());
            let loaded = poll.loaded;
            // Each new report moves the schedule draft along.
            effect(move || {
                if let Some(snapshot) = loaded.with(|l| l.value().cloned()) {
                    let _ = session::try_update(work, |work| work.follow(&snapshot));
                }
            });
            poll.start(fetch, |loaded| {
                if loaded
                    .value()
                    .is_some_and(|s| s.running || s.pause.is_some())
                {
                    Duration::from_secs(2)
                } else {
                    Duration::from_secs(10)
                }
            });
            Ok(Rc::new(Open {
                poll,
                work,
                owner: Owner::current(),
            }))
        })
    }

    /// Ends the page's `lease`; the last stops the pane's reads.
    pub fn close(lease: Lease, _cx: &mut ModuleCx) {
        OPEN.release(lease);
    }

    /// The pane, live.
    pub fn state(lease: Lease, _cx: &mut ModuleCx) -> Result<Memo<BackupsState>, String> {
        let lent = OPEN.leased(lease)?;
        let (loaded, work) = (lent.poll.loaded, lent.work);
        Ok(lent
            .page()
            .run(move || computed(move || state(&loaded.get(), &work.get(), Utc::now()))))
    }

    /// Reads the backups again now.
    pub fn retry(_cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        let poll = open.poll.clone();
        open.run(async move { poll.read(&fetch).await });
        Ok(())
    }

    /// Opens the destination (`"destination"`) or policy (`"policy"`)
    /// editor, or closes it (`"closed"`).
    pub fn editor(which: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        let Some(snapshot) = open.snapshot() else {
            return Ok(());
        };
        open.work(|work| match which.as_str() {
            "destination" => work.open_destination(&snapshot),
            "policy" => work.open_policy(&snapshot),
            _ => work.cancel(),
        });
        Ok(())
    }

    /// Changes a drafted field: `service`, `endpoint`, `region`, `bucket`,
    /// `prefix`, `accessKeyId`, `secret`, `pathStyle`, `hours`, `keep`,
    /// `localEnabled`, `localTime` or `localKeep`.
    pub fn edit(field: String, value: String, _cx: &mut ModuleCx) -> Result<(), String> {
        pane()?.work(|work| work.edit(&field, &value));
        Ok(())
    }

    /// Tests the drafted destination; a pass lets it be saved.
    pub fn test(_cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        let Some(snapshot) = open.snapshot() else {
            return Ok(());
        };
        let Some(Some((revision, input))) = open.work(|work| work.begin_test(&snapshot)) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let this = open.clone();
        open.run(async move {
            let result = client
                .test_backup_destination(revision, input)
                .await
                .map_err(|error| session::redact_keys(error.to_string()));
            this.work(|work| work.tested(result));
        });
        Ok(())
    }

    /// Saves the open editor, or turns automatic remote backups on or off
    /// (`enabled`), at the revision it was drafted from.
    pub fn save(enabled: Option<bool>, _cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        let Some(snapshot) = open.snapshot() else {
            return Ok(());
        };
        let Some(Some(settings)) = open.work(|work| work.begin_save(&snapshot, enabled)) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let this = open.clone();
        open.run(async move {
            match client.save_backups(settings).await {
                Ok(snapshot) => {
                    this.work(|work| work.saved(Ok(())));
                    this.land(snapshot);
                }
                Err(error) => {
                    this.work(|work| work.saved(Err(error.into())));
                }
            }
        });
        Ok(())
    }

    /// Saves the local schedule at the revision it was drafted from.
    pub fn save_local(_cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        let Some(snapshot) = open.snapshot() else {
            return Ok(());
        };
        let Some(Some(settings)) = open.work(|work| work.begin_save_local(&snapshot)) else {
            return Ok(());
        };
        let client = session::current()?.client.clone();
        let this = open.clone();
        open.run(async move {
            match client.save_local_backups(settings).await {
                Ok(snapshot) => {
                    this.work(|work| work.saved_local(Ok(())));
                    this.land(snapshot);
                }
                Err(error) => {
                    this.work(|work| work.saved_local(Err(error.into())));
                }
            }
        });
        Ok(())
    }

    /// Back to the saved local schedule.
    pub fn cancel_local(_cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        if let Some(snapshot) = open.snapshot() {
            open.work(|work| work.cancel_local(&snapshot));
        }
        Ok(())
    }

    /// Starts a remote backup now.
    pub fn run_now(_cx: &mut ModuleCx) -> Result<(), String> {
        let open = pane()?;
        let Some(snapshot) = open.snapshot() else {
            return Ok(());
        };
        if open.work(|work| work.begin_run(&snapshot)) != Some(true) {
            return Ok(());
        }
        let client = session::current()?.client.clone();
        let this = open.clone();
        open.run(async move {
            let result = client.clone().run_backup().await;
            let ok = result.is_ok();
            this.work(|work| work.ran(result.map_err(Outcome::from)));
            if ok && let Ok(snapshot) = client.backups().await {
                this.land(snapshot);
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> BackupSnapshot {
        serde_json::from_value(serde_json::json!({
            "revision": 3, "enabled": false, "interval_secs": 0, "keep": 7, "destination": null,
            "running": false, "next_backup_at": null,
            "estimate": {"bytes": 1208320, "basis": "Rough size."},
            "recent": [], "remote_count": 0, "remote_bytes": 0, "unavailable_reason": null,
            "last_error": null,
            "local": {"enabled": true, "time": "03:00", "timezone": "Indian/Reunion",
                "utc_offset_secs": 14400, "keep": 7, "managed_by_env": false, "next_at": null,
                "copies": 2, "bytes": 5120000, "free_bytes": null, "recent": []},
            "pause": null
        }))
        .unwrap()
    }

    #[test]
    fn a_destination_saves_only_after_a_test_of_the_same_fields() {
        let snapshot = snapshot();
        let mut work = Work::default();
        work.follow(&snapshot);
        work.open_destination(&snapshot);
        assert!(work.begin_test(&snapshot).is_none());
        assert_eq!(
            work.activity,
            Activity::Failed(
                "Enter an endpoint, bucket, access key ID, and secret access key.".into()
            )
        );
        for (field, value) in [
            ("endpoint", "https://r2.example"),
            ("bucket", "else"),
            ("accessKeyId", "AKIA"),
            ("secret", "shh"),
        ] {
            work.edit(field, value);
        }
        assert!(work.begin_save(&snapshot, None).is_none());
        assert_eq!(
            work.activity,
            Activity::Failed("Test this destination before saving.".into())
        );
        let (revision, input) = work.begin_test(&snapshot).unwrap();
        assert_eq!(
            (revision, input.secret_access_key.as_deref()),
            (3, Some("shh"))
        );
        work.tested(Ok("Connected to else.".into()));
        // A change after the test needs another.
        work.edit("prefix", "laptop");
        assert!(work.begin_save(&snapshot, None).is_none());
        work.begin_test(&snapshot).unwrap();
        work.tested(Ok("Connected.".into()));
        let settings = work.begin_save(&snapshot, None).unwrap();
        assert_eq!(settings.expected_revision, 3);
        assert_eq!(settings.destination.unwrap().prefix, "laptop");
        let shown = state(&Loaded::Ready(snapshot.clone()), &work, Utc::now());
        assert!(shown.saving && !shown.destination_form.unwrap().secret_note.is_empty());
        work.saved(Ok(()));
        assert_eq!(
            (work.editor.clone(), work.activity.clone()),
            (
                Editor::Closed,
                Activity::Done("Backup settings saved.".into())
            )
        );
    }

    #[test]
    fn an_unknown_save_says_so_and_keeps_the_edits() {
        let snapshot = snapshot();
        let mut work = Work::default();
        work.open_policy(&snapshot);
        work.edit("hours", "24");
        work.edit("keep", "14");
        let settings = work.begin_save(&snapshot, None).unwrap();
        assert_eq!((settings.interval_secs, settings.keep), (86_400, 14));
        work.saved(Err(Outcome::Unknown("The server did not answer.".into())));
        let shown = state(&Loaded::Ready(snapshot.clone()), &work, Utc::now());
        assert!(shown.unconfirmed);
        assert_eq!(
            shown.problem.as_deref(),
            Some(
                "Couldn't confirm the save. The server did not answer. Saving again is safe: it is refused if the first one went through."
            )
        );
        assert_eq!(shown.editor, "policy");
        work.edit("hours", "0.001");
        assert!(work.begin_save(&snapshot, None).is_none());
        assert_eq!(
            work.activity,
            Activity::Failed(
                "Use 0 for manual backups, or an interval from 1 minute to 30 days.".into()
            )
        );
    }

    #[test]
    fn an_unsaved_schedule_holds_other_actions_until_saved_or_cancelled() {
        let snapshot = snapshot();
        let mut work = Work::default();
        work.follow(&snapshot);
        work.edit("localTime", "04:30");
        assert!(
            !work.begin_run(&snapshot),
            "a dirty schedule holds the backup"
        );
        work.open_policy(&snapshot);
        assert_eq!(work.editor, Editor::Closed);
        // A newer report does not overwrite the owner's edits.
        let mut newer = snapshot.clone();
        newer.revision = 4;
        work.follow(&newer);
        assert_eq!(work.local.as_ref().unwrap().time, "04:30");
        let input = work.begin_save_local(&snapshot).unwrap();
        assert_eq!((input.time.as_str(), input.expected_revision), ("04:30", 3));
        work.saved_local(Err(Outcome::Failed("Revision conflict.".into())));
        assert_eq!(
            work.activity,
            Activity::Failed("Revision conflict. Your edits have been kept. Cancel to reload the saved schedule.".into())
        );
        work.cancel_local(&newer);
        assert_eq!(work.local.as_ref().unwrap().time, "03:00");
        work.edit("localTime", "25:00");
        assert!(work.begin_save_local(&snapshot).is_none());
        assert_eq!(
            work.activity,
            Activity::Failed("Enter a daily backup time in 24-hour HH:MM format.".into())
        );
    }

    #[test]
    fn the_pane_reads_as_the_desktop_words_it() {
        let snapshot = snapshot();
        let mut work = Work::default();
        work.follow(&snapshot);
        let shown = state(&Loaded::Ready(snapshot), &work, Utc::now());
        assert_eq!(
            (shown.status.as_str(), shown.tone.as_str()),
            ("No remote destination", "muted")
        );
        assert!(!shown.can_run);
        assert_eq!(
            shown
                .metrics
                .iter()
                .map(|m| m.value.as_str())
                .collect::<Vec<_>>(),
            ["Paused", "None yet", "0 copies"]
        );
        assert_eq!(shown.policy, "Manual only");
        let local = shown.local.unwrap();
        assert_eq!(local.metrics[2].value, "2 of 7");
        assert_eq!(
            local.metrics[2].detail,
            "5.1 MB on disk · free space unknown"
        );
        assert!(local.clock.starts_with("Indian/Reunion · server time "));
        assert_eq!(
            (interval(86_400), interval(172_800), interval(21_600)),
            (
                "Every 1 day".into(),
                "Every 2 days".into(),
                "Every 6 hours".into()
            )
        );
        assert_eq!(
            (countdown(0), countdown(59), countdown(3660)),
            ("Due now".into(), "In 1 min".into(), "In 1h 1m".into())
        );
    }

    #[test]
    fn a_started_backup_and_an_unknown_start_read_differently() {
        let snapshot = snapshot();
        let mut work = Work::default();
        assert!(work.begin_run(&snapshot));
        assert!(!work.begin_run(&snapshot), "one action at a time");
        work.ran(Err(Outcome::Unknown("Timed out.".into())));
        assert_eq!(
            work.activity,
            Activity::Unconfirmed(
                "Couldn't confirm the backup started. Timed out. The list shows it once it runs."
                    .into()
            )
        );
    }
}

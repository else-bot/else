//! `else-mcp` in a bot's computer: a script makes local shared MCP calls
//! while one `computer_run` command runs. The guest has no network route to
//! the API, so requests travel through a spool directory in the bot's
//! project mount, the one live channel between them. Each call runs under
//! the command's task grant and is logged like an `mcp_request`.

use std::fs::File;
use std::future::Future;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt as _};
use rustix::fs::{AtFlags, Mode, OFlags};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::AppState;
use crate::app::questions::Effect;
use crate::computers::ComputerManager;
use crate::grants::{Grant, Tool};
use crate::mcp::{Error, PackageId};

/// The spool's path under the project directory, which commands see as
/// `$HOME/work`.
const SPOOL: [&str; 2] = [".else", "mcp"];
const POLL: Duration = Duration::from_millis(50);
/// Calls of one command in flight at once; later requests wait in the spool.
const IN_FLIGHT: usize = 8;
/// Calls one command may make, so a runaway loop cannot flood the bot's
/// activity log.
const MAX_CALLS: usize = 500;
/// Directory entries one poll reads, however many the guest made.
const SCAN: usize = 1024;
const MAX_REQUEST: u64 = 1024 * 1024;
const MAX_TOOL_NAME: usize = 128;

/// One command's spool directory, emptied and removed when dropped, as far
/// as the guest left it in place. The guest renames a written request to
/// `<uuid>.req` and waits for `<uuid>.res`.
pub(super) struct Spool {
    dir: File,
    parent: File,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestCall {
    id: PackageId,
    name: String,
    #[serde(default = "empty_arguments")]
    arguments: Value,
    effect: Effect,
}

fn empty_arguments() -> Value {
    json!({})
}

impl Spool {
    /// A new spool in the bot's project directory, or `None` when there is
    /// none. Every path component is opened without following links,
    /// because the guest can replace any of them.
    pub(super) fn open(computers: &ComputerManager, bot_id: Uuid) -> Option<Self> {
        let mount = computers.project_mounts(bot_id).ok()?.into_iter().next()?;
        let opened = (|| -> rustix::io::Result<Self> {
            let mut parent: File = rustix::fs::open(
                &mount.host,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?
            .into();
            for component in SPOOL {
                parent = subdirectory(&parent, component, true)?;
            }
            let name = Uuid::new_v4().to_string();
            let dir = subdirectory(&parent, &name, false)?;
            Ok(Self { dir, parent, name })
        })();
        opened
            .inspect_err(|error| tracing::warn!(%error, "an else-mcp spool could not be made"))
            .ok()
    }

    /// The shell line that points `else-mcp` at this spool.
    pub(super) fn export(&self) -> String {
        format!(
            "export ELSE_MCP_DIR=\"$HOME/work/{}/{}\"\n",
            SPOOL.join("/"),
            self.name
        )
    }

    /// Answers the spool's requests until `command` finishes, then waits
    /// for the calls already sent, so each one is logged, and returns the
    /// command's output.
    pub(super) async fn serve<T>(
        &self,
        state: &AppState,
        grant: &Grant,
        command: impl Future<Output = T>,
    ) -> T {
        let mut command = std::pin::pin!(command);
        let mut running = FuturesUnordered::new();
        let mut taken = 0;
        let output = loop {
            let open = taken < MAX_CALLS;
            for (id, request) in self.take(IN_FLIGHT - running.len(), open) {
                taken += 1;
                let request = if taken > MAX_CALLS {
                    None
                } else {
                    Some(request)
                };
                running.push(async move {
                    let response = match request {
                        None => refusal(
                            "too_many_calls",
                            "This command made 500 else-mcp calls, the most one command may \
                             make. Split the work across commands.",
                        ),
                        Some(Ok(bytes)) => call(state, grant, &bytes).await,
                        Some(Err(message)) => refusal("invalid_request", message),
                    };
                    self.answer(&id, &response);
                });
            }
            tokio::select! {
                output = &mut command => break output,
                Some(()) = running.next(), if !running.is_empty() => {}
                () = tokio::time::sleep(POLL) => {}
            }
        };
        while running.next().await.is_some() {}
        output
    }

    /// Up to `room` waiting requests, each removed from the spool as it is
    /// taken, with its body when `read`. A poll looks at no more than
    /// [`SCAN`] entries, and only at canonical names, so the guest cannot
    /// make one poll expensive or spell one request two ways.
    fn take(&self, room: usize, read: bool) -> Vec<(String, Result<Vec<u8>, &'static str>)> {
        if room == 0 {
            return Vec::new();
        }
        let Ok(entries) = rustix::fs::Dir::read_from(&self.dir) else {
            return Vec::new();
        };
        let ids: Vec<String> = entries
            .take(SCAN)
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let stem = entry.file_name().to_str().ok()?.strip_suffix(".req")?;
                let id: Uuid = stem.parse().ok()?;
                (id.to_string() == stem).then(|| stem.to_owned())
            })
            .take(room)
            .collect();
        ids.into_iter()
            .map(|id| {
                let name = format!("{id}.req");
                let request = if read {
                    read_request(&self.dir, &name)
                } else {
                    Ok(Vec::new())
                };
                let _ = rustix::fs::unlinkat(&self.dir, &name, AtFlags::empty());
                (id, request)
            })
            .collect()
    }

    /// Publishes a response by rename, so the guest never reads part of one.
    fn answer(&self, id: &str, response: &Value) {
        let part = format!("{id}.part");
        let written = (|| -> std::io::Result<()> {
            let mut file: File = rustix::fs::openat(
                &self.dir,
                &part,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )?
            .into();
            file.write_all(&serde_json::to_vec(response)?)?;
            rustix::fs::renameat(&self.dir, &part, &self.dir, format!("{id}.res"))?;
            Ok(())
        })();
        if let Err(error) = written {
            let _ = rustix::fs::unlinkat(&self.dir, &part, AtFlags::empty());
            tracing::warn!(%error, "an else-mcp response could not be written");
        }
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        if let Ok(entries) = rustix::fs::Dir::read_from(&self.dir) {
            for entry in entries.filter_map(Result::ok) {
                let name = entry.file_name();
                if name.to_bytes() != b"." && name.to_bytes() != b".." {
                    let _ = rustix::fs::unlinkat(&self.dir, name, AtFlags::empty());
                }
            }
        }
        let _ = rustix::fs::unlinkat(&self.parent, &self.name, AtFlags::REMOVEDIR);
    }
}

/// `name` under `parent`, created if missing, or required to be new
/// unless `existing`.
fn subdirectory(parent: &File, name: &str, existing: bool) -> rustix::io::Result<File> {
    match rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
        Err(rustix::io::Errno::EXIST) if existing => {}
        other => other?,
    }
    Ok(rustix::fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?
    .into())
}

fn read_request(dir: &File, name: &str) -> Result<Vec<u8>, &'static str> {
    const UNREADABLE: &str = "The request is not a regular file of at most 1 MiB.";
    let file: File = rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| UNREADABLE)?
    .into();
    let metadata = file.metadata().map_err(|_| UNREADABLE)?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > MAX_REQUEST {
        return Err(UNREADABLE);
    }
    let mut bytes = Vec::new();
    match file.take(MAX_REQUEST + 1).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 <= MAX_REQUEST => Ok(bytes),
        _ => Err(UNREADABLE),
    }
}

fn refusal(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message}})
}

/// Runs one guest call as a local `tools/call`, with the grant check and
/// activity log an `mcp_request` gets.
async fn call(state: &AppState, grant: &Grant, bytes: &[u8]) -> Value {
    let call = match serde_json::from_slice::<GuestCall>(bytes) {
        Ok(call)
            if (1..=MAX_TOOL_NAME).contains(&call.name.len()) && call.arguments.is_object() =>
        {
            call
        }
        _ => {
            return refusal(
                "invalid_request",
                "Give an installed MCP id, a tool name of at most 128 bytes, object arguments, \
                 and an effect.",
            );
        }
    };
    let (response, log) = if call.effect != Effect::Local {
        (
            refusal(
                "not_local",
                "else-mcp makes local calls only. Make destructive or external calls with \
                 mcp_request, which asks the owner. Nothing was done.",
            ),
            "shared MCP request from the computer refused: not local",
        )
    } else if let Err(error) = crate::http::tools::check(state, grant, &[Tool::Mcp]).await {
        (
            refusal(error.code, &error.message),
            "shared MCP request from the computer refused",
        )
    } else {
        let params = json!({"name": call.name, "arguments": call.arguments});
        match state
            .mcps
            .request(
                &call.id,
                "tools/call".into(),
                params,
                crate::http::shared_mcp::while_live(state, grant),
            )
            .await
        {
            Ok(result) if result["isError"] == true => (
                json!({"result": result}),
                "shared MCP request from the computer returned an error",
            ),
            Ok(result) => (
                json!({"result": result}),
                "shared MCP request from the computer completed",
            ),
            Err(Error::AuthRequired(_) | Error::AuthChallenge(_)) => (
                refusal(
                    "auth_required",
                    "The owner must sign in to this MCP. Call mcp_connect, then run the \
                     script again.",
                ),
                "shared MCP request from the computer failed",
            ),
            Err(error) => (
                refusal(error.code(), &error.to_string()),
                "shared MCP request from the computer failed",
            ),
        }
    };
    let logged = json!({
        "id": call.id,
        "method": "tools/call",
        "tool": call.name,
        "effect": format!("{:?}", call.effect).to_lowercase(),
        "via": "else-mcp",
    });
    crate::http::mcp::record(state, grant, "mcp_request", &logged, log).await;
    response
}

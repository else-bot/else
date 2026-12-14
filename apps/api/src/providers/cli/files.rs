//! Private files in a bot's provider home.

use std::fs;
use std::path::Path;

use uuid::Uuid;

/// Environment variable carrying the turn's task grant; provider
/// configurations reference it, so the grant is not written to disk.
/// Antigravity, which expands no variables in its MCP config, is the
/// exception: its file holds the grant until the attempt ends.
pub const GRANT_ENV: &str = "ELSE_TASK_GRANT";

/// Replace `dir/name` atomically with a private (0600) file. The temporary
/// file is created exclusively, so a planted symlink is never written
/// through and a crash never leaves a partial file under `name`.
pub fn replace_private(dir: &Path, name: &str, contents: &[u8]) -> std::io::Result<()> {
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("provider home is not a directory"));
    }
    crate::private_file::replace(&dir.join(name), contents)
}

/// Point `dir/name` at the host login `source`, replacing whatever is there
/// (an earlier link, or a placeholder file). The login is never copied, so
/// token refreshes write through to the one file.
pub fn link_login(dir: &Path, name: &str, source: &Path) -> std::io::Result<()> {
    let temp = dir.join(format!(".{name}.{}.link", Uuid::new_v4()));
    std::os::unix::fs::symlink(source, &temp)?;
    fs::rename(&temp, dir.join(name)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// Where every turn of a CLI that loads hooks, rules, plugins or MCP
/// servers from its workspace runs: a directory only else.bot writes. The
/// bot's project is its computer's `~/work`, which a guest can write, so it
/// is never the workspace; turns reach it by path.
pub fn private_workspace(home: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = home.join("workspace");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The host shell hook for `provider` on the same server as the MCP
/// endpoint at `url`, naming the bot's project:
/// `/hooks/v1/<provider>/pre-tool-use?project=<dir>`.
pub fn hook_url(url: &str, provider: &str, project: &Path) -> Option<String> {
    const PATH: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.');
    let project = project.to_string_lossy();
    let project = percent_encoding::utf8_percent_encode(&project, PATH);
    url.strip_suffix("/tools/v1/mcp")
        .map(|base| format!("{base}/hooks/v1/{provider}/pre-tool-use?project={project}"))
}

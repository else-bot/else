// The version and commit this build reports: the updater compares them with
// what the installation has to notice an app updated from a terminal. The
// version is the root workspace's (this crate stays out of that workspace,
// so it reads the root Cargo.toml), which the release commit bumps.
use std::{env, path::PathBuf};

#[path = "../../build_support/release_version.rs"]
mod release_version;

fn main() {
    println!("cargo:rerun-if-changed=../../build_support/release_version.rs");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    let manifest_dir = source_dir(PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo manifest dir"),
    ));
    let root = std::fs::read_to_string(manifest_dir.join("../../Cargo.toml"))
        .expect("the root Cargo.toml");
    let workspace = workspace_version(&root).expect("a [workspace.package] version");
    println!(
        "cargo:rustc-env=ELSE_VERSION={}",
        release_version::version(&manifest_dir, &workspace)
    );
    let commit = std::process::Command::new("git")
        .current_dir(&manifest_dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .unwrap_or_default();
    println!("cargo:rustc-env=ELSE_COMMIT={}", commit.trim());
}

/// This crate's own directory. When the app also depends on a crates.io
/// nshm built for an older NSH, `nsh` builds a generated copy of this
/// manifest elsewhere and names the real directory in `nsh-source-dir`.
fn source_dir(manifest_dir: PathBuf) -> PathBuf {
    let marker = manifest_dir.join("nsh-source-dir");
    println!("cargo:rerun-if-changed={}", marker.display());
    match std::fs::read_to_string(&marker) {
        Ok(source) => PathBuf::from(source.trim()),
        Err(_) => manifest_dir,
    }
}

/// `version = "X.Y.Z"` under `[workspace.package]`.
fn workspace_version(manifest: &str) -> Option<String> {
    manifest
        .lines()
        .skip_while(|line| line.trim() != "[workspace.package]")
        .skip(1)
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| {
            let value = line.trim().strip_prefix("version")?.trim_start();
            let value = value.strip_prefix('=')?.trim();
            Some(value.strip_prefix('"')?.strip_suffix('"')?.to_owned())
        })
}

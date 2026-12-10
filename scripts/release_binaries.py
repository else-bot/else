#!/usr/bin/env python3
"""Package native release builds and collect the complete release asset set.

    release_binaries.py --platform linux-amd64 --api target/x86_64-unknown-linux-gnu/release/else-api
    release_binaries.py --platform macos-arm64 --desktop apps/desktop/.nsh/out/else.bot.app

The API archive holds the `else-api` executable. The desktop archive holds
the app as `nsh package` wrote it: `else.bot.app` on macOS, the `else.bot`
directory (its `elsebot` runner, `nsh/` and desktop entry) on Linux. Each
desktop build must name this release's version and the app's identifier.
"""
import argparse
import hashlib
import json
from pathlib import Path
import plistlib
import tarfile
import tempfile
import tomllib

PLATFORMS = ("linux-amd64", "linux-arm64", "macos-arm64")
BINARIES = ("else-api", "else-desktop")
IDENTIFIER = "bot.else.desktop"
# `nsh package` names the runner after nsh.json's "name" without its dot.
EXECUTABLE = "elsebot"


def archive_name(binary, version, platform):
    return f"{binary}-v{version}-{platform}.tar.gz"


def desktop_member(platform):
    """The app's top-level entry in the desktop archive."""
    return "else.bot.app" if platform.startswith("macos") else "else.bot"


def desktop_executable(platform):
    """The app's runner, relative to the archive's root."""
    if platform.startswith("macos"):
        return f"else.bot.app/Contents/MacOS/{EXECUTABLE}"
    return f"else.bot/{EXECUTABLE}"


def desktop_version(platform, app):
    """The version an `nsh package` build names, after checking it is this app."""
    if platform.startswith("macos"):
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        identifier, version = info.get("CFBundleIdentifier"), info.get("CFBundleShortVersionString")
        executable = info.get("CFBundleExecutable")
        if executable != EXECUTABLE:
            raise ValueError(f"{app} runs {executable!r}, not {EXECUTABLE!r}")
    else:
        info = json.loads((app / "nsh/app.json").read_text())
        identifier, version = info.get("id"), info.get("version")
    if identifier != IDENTIFIER:
        raise ValueError(f"{app} is {identifier!r}, not {IDENTIFIER!r}")
    return version


def _executable(path):
    return path.is_file() and not path.is_symlink() and path.stat().st_mode & 0o111


def _write(archive, fill):
    """Write ARCHIVE through FILL(tar) beside it, replacing it only when complete."""
    with tempfile.TemporaryDirectory(dir=archive.parent) as directory:
        staged = Path(directory) / archive.name
        with tarfile.open(staged, "w:gz") as tar:
            fill(tar)
        staged.replace(archive)
    print(archive)


def package_api(version, platform, binary, output):
    binary = Path(binary)
    if not _executable(binary):
        raise ValueError(f"missing executable: {binary}")
    output.mkdir(parents=True, exist_ok=True)

    def fill(tar):
        info = tar.gettarinfo(binary, arcname="else-api")
        info.mode = 0o755
        with binary.open("rb") as file:
            tar.addfile(info, file)
    _write(output / archive_name("else-api", version, platform), fill)


def package_desktop(version, platform, app, output):
    app = Path(app)
    runner = app / desktop_executable(platform).split("/", 1)[1]
    if not _executable(runner):
        raise ValueError(f"missing executable: {runner}")
    found = desktop_version(platform, app)
    if found != version:
        raise ValueError(f"{app} is version {found!r}, not {version!r}")
    output.mkdir(parents=True, exist_ok=True)
    _write(output / archive_name("else-desktop", version, platform),
           lambda tar: tar.add(app, arcname=desktop_member(platform)))


def release_assets(version, directory):
    archives = [directory / archive_name(binary, version, platform)
                for platform in PLATFORMS for binary in BINARIES]
    for path in archives:
        if not path.is_file() or path.stat().st_size == 0:
            raise ValueError(f"missing release archive: {path}")
    checksums = directory / "SHA256SUMS"
    lines = []
    for path in archives:
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        lines.append(f"{digest}  {path.name}\n")
    checksums.write_text("".join(lines))
    return [*archives, checksums]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--platform", required=True, choices=PLATFORMS)
    parser.add_argument("--api", type=Path, help="the else-api executable")
    parser.add_argument("--desktop", type=Path, help="the app nsh package wrote")
    parser.add_argument("--output", type=Path, default=Path("target/release-assets"))
    args = parser.parse_args()
    if not args.api and not args.desktop:
        parser.error("name --api, --desktop or both")
    with Path("Cargo.toml").open("rb") as file:
        version = tomllib.load(file)["workspace"]["package"]["version"]
    if args.api:
        package_api(version, args.platform, args.api, args.output)
    if args.desktop:
        package_desktop(version, args.platform, args.desktop, args.output)


if __name__ == "__main__":
    main()

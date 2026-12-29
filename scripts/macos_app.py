#!/usr/bin/env python3
"""Publish an installation's macOS app: a complete copied bundle, replaced whole.

    macos_app.py --bundle app-current/app/else.bot.app --app ~/Applications/else.bot.app \
        --home ~/.else

The bundle is the release's `else.bot.app` as `nsh package` built it, plus
Contents/Resources/installation.json, which names only the installation root
(no settings, paths to secrets, or environment) and the digest of the bundle
it was copied from. Adding the marker breaks the bundle's ad hoc seal, so the
copy is signed ad hoc again. An app already there is replaced only when this
installation published it, which includes the GPUI app earlier releases
published under the same name and identifier: the new app then reads the same
profile. A running app keeps the executable it mapped: the old bundle is
renamed away, never overwritten. Exit status 3 means the app belongs to
something else and was left alone.
"""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import uuid

IDENTIFIER = "bot.else.desktop"
NAME = "else.bot"
EXECUTABLE = "elsebot"
CODESIGN = Path("/usr/bin/codesign")
FOREIGN = 3


def contents(app):
    return app / "Contents"


def digest(bundle):
    """A digest of every file, link and directory name in BUNDLE."""
    total = hashlib.sha256()
    for path in sorted(bundle.rglob("*")):
        relative = path.relative_to(bundle).as_posix().encode()
        if path.is_symlink():
            total.update(b"L" + relative + b"\0" + os.readlink(path).encode() + b"\0")
        elif path.is_file():
            with path.open("rb") as file:
                total.update(b"F" + relative + b"\0" + hashlib.file_digest(file, "sha256").digest())
        else:
            total.update(b"D" + relative + b"\0")
    return total.hexdigest()


def marker(home, source):
    return json.dumps({"home": str(home), "source": source}).encode() + b"\n"


def owner(app):
    try:
        home = Path(json.loads((contents(app) / "Resources/installation.json").read_text())["home"])
        return home.resolve() if home.is_absolute() else None
    except (OSError, ValueError, KeyError, TypeError):
        return None


def current(app, home, source):
    parts = contents(app)
    try:
        return ((parts / "Resources/installation.json").read_bytes() == marker(home, source)
                and (parts / "MacOS" / EXECUTABLE).is_file())
    except OSError:
        return False


def sign(app):
    """Seal the copy again, ad hoc, now that it holds the marker. Off macOS
    (the installer's tests) there is nothing to sign with."""
    if not CODESIGN.exists():
        return
    result = subprocess.run([str(CODESIGN), "--force", "--sign", "-", "--preserve-metadata=entitlements,flags", str(app)], capture_output=True, text=True)
    if result.returncode:
        raise SystemExit(f"macos_app.py: cannot sign {app}: {result.stderr.strip()}")


def recover(app, home):
    for leftover in sorted(app.parent.glob(f".{app.name}.*")):
        if (not re.fullmatch(rf"\.{re.escape(app.name)}\.[0-9a-f]{{32}}\.(new|old)", leftover.name)
                or leftover.is_symlink() or owner(leftover) != home):
            continue
        if leftover.name.endswith(".old") and not app.exists() and not app.is_symlink():
            leftover.rename(app)
        else:
            shutil.rmtree(leftover, ignore_errors=True)


def publish(bundle, app, home):
    bundle, home = Path(bundle).resolve(strict=True), Path(home)
    if not home.is_absolute():
        raise SystemExit("macos_app.py: --home must be an absolute path")
    info = plistlib.loads((contents(bundle) / "Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != IDENTIFIER or info.get("CFBundleExecutable") != EXECUTABLE:
        raise SystemExit(f"macos_app.py: {bundle} is not the {NAME} app")
    home = home.resolve(strict=True)
    app.parent.mkdir(parents=True, exist_ok=True)
    app = app.parent.resolve() / app.name
    lock_path = app.parent / f".{app.name}.lock"
    with os.fdopen(os.open(lock_path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600), "a+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        return publish_locked(bundle, app, home)


def publish_locked(bundle, app, home):
    recover(app, home)
    source = digest(bundle)
    if app.exists() or app.is_symlink():
        if app.is_symlink() or owner(app) != home:
            print(f"{app} was not installed for {home}; leaving it alone", file=sys.stderr)
            return FOREIGN
        if current(app, home, source):
            return 0
    tag = uuid.uuid4().hex
    staged, old = app.parent / f".{app.name}.{tag}.new", app.parent / f".{app.name}.{tag}.old"
    try:
        shutil.copytree(bundle, staged, symlinks=True)
        # The marker is written before the copy is signed, so a bundle with
        # the marker always names its owner, even if signing fails.
        (contents(staged) / "Resources").mkdir(exist_ok=True)
        (contents(staged) / "Resources/installation.json").write_bytes(marker(home, source))
        sign(staged)
        if app.exists():
            app.rename(old)
        try:
            staged.rename(app)
        except OSError:
            if old.exists():
                old.rename(app)
            raise
    finally:
        shutil.rmtree(staged, ignore_errors=True)
    shutil.rmtree(old, ignore_errors=True)
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--bundle", required=True, type=Path, help="the release's else.bot.app")
    parser.add_argument("--app", required=True, type=Path)
    parser.add_argument("--home", required=True)
    args = parser.parse_args(argv)
    return publish(args.bundle, args.app, args.home)


if __name__ == "__main__":
    sys.exit(main())

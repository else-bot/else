#!/usr/bin/env python3
"""Exercise release downloads and source fallback with local Git tags and assets."""
import contextlib
from functools import partial
import http.server
import io
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

import release_binaries

ROOT = Path(__file__).resolve().parents[1]
VERSIONS = ("0.0.1", "0.0.2")

SETUP = r'''
set -euo pipefail
source "$TEST_INSTALLER"
detect_platform() {
    DISTRO="$TEST_DISTRO"
    DISTRO_NAME=fixture
    DISTRO_VERSION="${TEST_DISTRO_VERSION:-}"
    DISTRO_ID="${TEST_DISTRO_ID:-$TEST_DISTRO}"
    OS=Linux
    ARCH="$TEST_ARCH"
}
linux_packages() { apt_packages > "$TEST_PACKAGES"; }
# The GTK 4 a derivative's archive offers, for the app's platform check.
if [ -n "${TEST_GTK:-}" ]; then
    apt-cache() { printf '  Candidate: %s\n' "$TEST_GTK"; }
    dpkg() { [ "$(printf '%s\n%s\n' "$4" "$2" | sort -V | head -1)" = "$4" ]; }
fi
ensure_bootstrap_tools() { command -v git curl >/dev/null; }
if [ "${TEST_SERVER:-0}" = 1 ]; then
    linux_access() { :; }
    ensure_msb() { :; }
    decide_guest_image() { GUEST_IMAGE_STATE=skip; }
    refresh_provider_paths() { :; }
    check_providers() { :; }
    api_running() { [ "${TEST_RUNNING:-1}" = 1 ]; }
    prepare_running_api() { echo gate >> "$ELSE_HOME/server-actions"; }
    elsebot() { echo "$*" >> "$ELSE_HOME/server-actions"; }
    run_setup() { [ "${TEST_FAIL_SETUP:-0}" != 1 ]; }
    start_api() { echo ready >> "$ELSE_HOME/server-actions"; }
fi
'''

ACTION = r'''
if [ "$TEST_ACTION" = main ]; then
    main "$@"
else
    detect_platform
    COMPONENTS="$TEST_COMPONENTS"
    install_release "$ELSE_VERSION"
    switch_to "$ELSE_VERSION"
fi
'''

HARNESS = SETUP + ACTION
TAGGED_INSTALLER = 'if [ "${1:-}" = --help ]; then bash "$TEST_INSTALLER" --help; exit; fi\n' + HARNESS


def executable(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(0o755)


def desktop_app(root, platform, version):
    """What `nsh package` writes for PLATFORM: the bundle or the Linux directory."""
    if platform.startswith("macos"):
        app = root / "else.bot.app"
        executable(app / "Contents/MacOS/elsebot", "#!/bin/sh\n")
        (app / "Contents/Info.plist").write_bytes(plistlib.dumps({
            "CFBundleIdentifier": "bot.else.desktop", "CFBundleExecutable": "elsebot",
            "CFBundleShortVersionString": version}))
    else:
        app = root / "else.bot"
        executable(app / "elsebot", "#!/bin/sh\n")
        (app / "nsh").mkdir()
        (app / "nsh/app.json").write_text(json.dumps({"name": "else.bot", "id": "bot.else.desktop", "version": version}))
    return app


# `nsh package` for the source builds: records the build beside Cargo's and
# writes the app for its target at the version it is given.
FAKE_NSH = r'''#!/usr/bin/env python3
import json, os, plistlib, sys
from pathlib import Path
if sys.argv[1:] == ["--version"]:
    print("nsh 0.10.0")
    sys.exit()
args = sys.argv[1:]
value = lambda flag, default=None: args[args.index(flag) + 1] if flag in args else default
build = Path(os.environ["CARGO_TARGET_DIR"]).parent
build.mkdir(parents=True, exist_ok=True)
with open(build / "compiled", "a") as compiled:
    compiled.write("else-desktop\n")
with open(build / "nsh-calls", "a") as calls:
    calls.write(" ".join(args) + "\n")
version = value("--app-version") or json.loads(Path("nsh.json").read_text())["version"]
out = Path(value("-o"))
if value("--target") == "macos":
    app = out / "else.bot.app/Contents"
    (app / "MacOS").mkdir(parents=True)
    (app / "MacOS/elsebot").write_text("#!/bin/sh\n")
    (app / "Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier": "bot.else.desktop",
        "CFBundleExecutable": "elsebot", "CFBundleShortVersionString": version}))
    runner = app / "MacOS/elsebot"
else:
    app = out / "else.bot"
    (app / "nsh").mkdir(parents=True)
    (app / "nsh/app.json").write_text(json.dumps({"id": "bot.else.desktop", "version": version}))
    runner = app / "elsebot"
    runner.write_text("#!/bin/sh\n")
runner.chmod(0o755)
'''


class Downloads(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.repo = self.root / "repo"
        self.repo.mkdir()
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Installer test")
        self.git("config", "user.email", "installer@example.invalid")
        self.git("config", "commit.gpgsign", "false")
        self.git("config", "tag.gpgsign", "false")
        (self.repo / "scripts").mkdir()
        for name in ("elsebot", "macos_app.py"):
            shutil.copy2(ROOT / "scripts" / name, self.repo / "scripts" / name)
        shutil.copytree(ROOT / "media", self.repo / "media")
        (self.repo / "install.sh").write_text(TAGGED_INSTALLER)
        (self.repo / "apps/desktop").mkdir(parents=True)
        for version in VERSIONS:
            (self.repo / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
            (self.repo / "apps/desktop/nsh.json").write_text(json.dumps({"name": "else.bot", "version": version}))
            self.git("add", "-A")
            self.git("commit", "-qm", version)
            self.git("tag", f"v{version}")
            self.assets(version)
        latest = self.root / "releases/latest/download"
        latest.mkdir(parents=True)
        shutil.copy2(self.root / "releases/download/v0.0.2/SHA256SUMS", latest / "SHA256SUMS")
        self.requests = []
        requests = self.requests
        self.http_errors = {}
        http_errors = self.http_errors

        class Handler(http.server.SimpleHTTPRequestHandler):
            def do_GET(self):
                requests.append(self.path)
                if self.path in http_errors:
                    self.send_error(http_errors[self.path])
                    return
                super().do_GET()

            def do_HEAD(self):
                if self.path in http_errors:
                    self.send_error(http_errors[self.path])
                    return
                super().do_HEAD()

            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), partial(Handler, directory=str(self.root)))
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(server.server_close)
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)
        self.home = self.root / "home"
        self.home.mkdir()
        self.installation = self.home / "installation"
        self.environment = dict(os.environ, HOME=str(self.home), XDG_CONFIG_HOME=str(self.home / ".config"),
                                XDG_DATA_HOME=str(self.home / ".local/share"), ELSE_HOME=str(self.installation),
                                ELSE_REPO=str(self.repo), ELSE_RELEASES_URL=f"http://127.0.0.1:{server.server_port}/releases",
                                ELSE_INSTALL_NO_SYSTEMD="1", ELSE_AUTOSTART="0",
                                TEST_INSTALLER=str(ROOT / "install.sh"), TEST_DISTRO="debian", TEST_ARCH="x86_64",
                                TEST_ACTION="main", TEST_COMPONENTS="both", TEST_PACKAGES=str(self.root / "packages"),
                                TEST_SCRIPTS=str(ROOT / "scripts"))
        for key in ("ELSE_VERSION", "ELSE_INSTALL_STAGE", "ELSE_INSTALL_TEST_CACHE", "ELSE_INSTALL_TEST_PROFILE"):
            self.environment.pop(key, None)

    def git(self, *args):
        return subprocess.run(["git", *args], cwd=self.repo, capture_output=True, check=True, text=True)

    def assets(self, version, binary_version=None):
        built = binary_version or version
        source = self.root / f"bin-{version}"
        shutil.rmtree(source, ignore_errors=True)
        api = source / "else-api"
        executable(api, f"#!/bin/sh\nprintf '%s\\n' 'else-api {built}'\n")
        output = self.root / f"releases/download/v{version}"
        # A build of another version is packaged as if it were this one.
        with contextlib.redirect_stdout(io.StringIO()), \
                patch.object(release_binaries, "desktop_version", return_value=version):
            for platform in release_binaries.PLATFORMS:
                release_binaries.package_api(version, platform, api, output)
                app = desktop_app(source / platform, platform, built)
                release_binaries.package_desktop(version, platform, app, output)
        release_binaries.release_assets(version, output)

    def run_installer(self, *args, success=True, before_action="", **environment):
        result = subprocess.run(["bash", "-c", SETUP + before_action + ACTION, "installer-test", *args],
                                env=dict(self.environment, **environment), capture_output=True, text=True)
        if success:
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def test_latest_tagged_app_install_and_repeat(self):
        self.run_installer("--yes", "--app-only")
        self.assertEqual((self.installation / "current").readlink(), Path("versions/0.0.2"))
        self.assertTrue((self.installation / "current/bin/else-desktop").is_file())
        self.assertFalse((self.installation / "current/bin/else-api").exists())
        self.assertFalse((self.installation / "toolchain").exists())
        packages = (self.root / "packages").read_text().split()
        self.assertNotIn("build-essential", packages)
        self.assertFalse(any(package.endswith("-dev") for package in packages))
        self.assertEqual(self.requests, ["/releases/download/v0.0.2/SHA256SUMS",
                                       "/releases/download/v0.0.2/else-desktop-v0.0.2-linux-amd64.tar.gz"])
        self.requests.clear()
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual(self.requests, [])

    def test_latest_tag_ahead_of_published_binaries_builds_from_source(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.source_toolchain()
        for version in ("0.0.10", "0.0.3", "0.0.11-rc.1"):
            (self.repo / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
            self.git("add", "Cargo.toml")
            self.git("commit", "-qm", version)
            self.git("tag", f"v{version}")
        self.requests.clear()
        self.run_installer("--yes", "--app-only")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.10"))
        self.assertEqual(self.pointer("app-previous"), Path("versions/0.0.2"))
        self.assertEqual((self.installation / "build/compiled").read_text().split(), ["else-desktop"])
        self.assertEqual(subprocess.check_output(
            [self.installation / "app-current/bin/else-desktop", "--version"], text=True).strip(),
            "else-desktop 0.0.10")
        self.assertIn("build-essential", (self.root / "packages").read_text().split())
        self.assertTrue(self.requests)
        self.assertTrue(all(path.startswith("/releases/download/v0.0.10/") for path in self.requests))

    def test_all_platforms_and_components(self):
        for distro, arch, platform in (("debian", "x86_64", "linux-amd64"),
                                      ("ubuntu", "aarch64", "linux-arm64"),
                                      ("macos", "aarch64", "macos-arm64")):
            for components in ("server", "app", "both"):
                with self.subTest(platform=platform, components=components):
                    destination = self.home / f"{platform}-{components}"
                    self.requests.clear()
                    self.run_installer(TEST_ACTION="release", TEST_COMPONENTS=components,
                                       TEST_DISTRO=distro, TEST_ARCH=arch, ELSE_HOME=str(destination), ELSE_VERSION="0.0.2")
                    expected = {"else-api", "else-desktop"} if components == "both" else {
                        "else-api" if components == "server" else "else-desktop"}
                    self.assertEqual({path.name for path in (destination / "current/bin").iterdir()}, expected)
                    self.assertEqual(set(self.requests), {"/releases/download/v0.0.2/SHA256SUMS", *[
                        f"/releases/download/v0.0.2/{name}-v0.0.2-{platform}.tar.gz" for name in expected]})

    def test_macos_app_bundle_has_installation_owner(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2", TEST_DISTRO="macos", TEST_ARCH="aarch64")
        app = self.installation / "Applications/else.bot.app/Contents"
        self.assertTrue((app / "MacOS/elsebot").is_file())
        info = plistlib.loads((app / "Info.plist").read_bytes())
        self.assertEqual(info["CFBundleIdentifier"], "bot.else.desktop")
        self.assertEqual(json.loads((app / "Resources/installation.json").read_text())["home"], str(self.installation.resolve()))
        self.assertTrue((self.installation / "versions/0.0.2/app/else.bot.app/Contents/MacOS/elsebot").is_file())
        self.assertFalse((self.installation / "versions/0.0.2/app/else.bot.app/Contents/Resources").exists(),
                         "the release keeps the bundle as built; only the published copy names its owner")
        self.assertFalse((self.installation / "toolchain").exists())

    def test_macos_app_replaces_the_gpui_app_this_installation_published(self):
        app = self.installation / "Applications/else.bot.app"
        (app / "Contents/MacOS").mkdir(parents=True)
        (app / "Contents/MacOS/else-desktop").write_text("the GPUI app")
        (app / "Contents/Resources").mkdir()
        (app / "Contents/Resources/installation.json").write_text(json.dumps({"home": str(self.installation)}))
        (self.installation / "config").mkdir(parents=True)
        (self.installation / "config/desktop.servers.json").write_text("saved servers")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2", TEST_DISTRO="macos", TEST_ARCH="aarch64")
        self.assertEqual(sorted(path.name for path in (app / "Contents/MacOS").iterdir()), ["elsebot"])
        self.assertEqual(json.loads((app / "Contents/Resources/installation.json").read_text())["home"],
                         str(self.installation.resolve()))
        self.assertEqual((self.installation / "config/desktop.servers.json").read_text(), "saved servers")

    def test_linux_app_is_unpacked_with_its_launcher(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        release = self.installation / "versions/0.0.2"
        self.assertEqual(json.loads((release / "app/else.bot/nsh/app.json").read_text())["version"], "0.0.2")
        launcher = subprocess.run([str(self.installation / "bin/else-desktop"), "--version"],
                                  capture_output=True, text=True, check=True)
        self.assertEqual(launcher.stdout, "else-desktop 0.0.2\n")
        runner = release / "app/else.bot/elsebot"
        runner.write_text("#!/bin/sh\necho \"runner $ELSE_HOME\"\n")
        result = subprocess.run([str(self.installation / "bin/else-desktop")], capture_output=True, text=True,
                                check=True, env=dict(self.environment, ELSE_HOME="/fixture/home"))
        self.assertEqual(result.stdout, "runner /fixture/home\n")

    def test_desktop_app_is_refused_on_linux_without_gtk_4_14(self):
        for distro, version in (("debian", "12"), ("ubuntu", "22.04")):
            with self.subTest(distro=distro):
                result = self.run_installer("--yes", "--app-only", "--version", "0.0.2", success=False,
                                            TEST_DISTRO=distro, TEST_DISTRO_VERSION=version)
                self.assertIn("GTK 4.14", result.stderr)
                self.assertFalse((self.installation / "versions/0.0.2").exists())

    def test_a_derivative_is_judged_by_the_gtk_its_archive_offers(self):
        # Mint 22 numbers its own releases but is built on Ubuntu 24.04.
        self.run_installer("--yes", "--app-only", "--version", "0.0.2", TEST_DISTRO="ubuntu",
                           TEST_DISTRO_ID="linuxmint", TEST_DISTRO_VERSION="22.1", TEST_GTK="4.14.2+ds-1ubuntu1")
        self.assertTrue((self.installation / "versions/0.0.2/bin/else-desktop").is_file())
        # MX 23 is built on Debian 12.
        result = self.run_installer("--yes", "--app-only", "--version", "0.0.1", success=False, TEST_DISTRO="debian",
                                    TEST_DISTRO_ID="mx", TEST_DISTRO_VERSION="23", TEST_GTK="4.8.3+ds-2")
        self.assertIn("GTK 4.14", result.stderr)
        self.assertFalse((self.installation / "versions/0.0.1").exists())

    def test_linux_launcher_has_icon(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        share = self.home / ".local/share"
        # Named after the app's id: notifications and the launcher badge name it.
        launcher = (share / "applications/bot.else.desktop.desktop").read_text()
        self.assertIn("Icon=else-bot\n", launcher)
        self.assertIn("StartupWMClass=bot.else.desktop\n", launcher)
        self.assertEqual((share / "icons/hicolor/scalable/apps/else-bot.svg").read_bytes(),
                         (ROOT / "media/branding/else-bot.svg").read_bytes())

    def test_linux_update_replaces_the_earlier_launcher(self):
        applications = self.home / ".local/share/applications"
        applications.mkdir(parents=True)
        earlier = applications / "else-bot.desktop"
        earlier.write_text(f"[Desktop Entry]\nExec={self.installation}/bin/elsebot desktop\n")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertFalse(earlier.exists())
        self.assertTrue((applications / "bot.else.desktop.desktop").is_file())

    def test_linux_update_keeps_another_installations_launcher(self):
        applications = self.home / ".local/share/applications"
        applications.mkdir(parents=True)
        other = applications / "else-bot.desktop"
        other.write_text("[Desktop Entry]\nExec=/another/bin/elsebot desktop\n")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual(other.read_text(), "[Desktop Entry]\nExec=/another/bin/elsebot desktop\n")

    def test_update_keeps_previous_version(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.1")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual((self.installation / "current").readlink(), Path("versions/0.0.2"))
        self.assertTrue((self.installation / "versions/0.0.1/bin/else-desktop").is_file())

    def pointer(self, name):
        return (self.installation / name).readlink()

    def install_both(self, version="0.0.1", **environment):
        self.run_installer("--yes", "--both", "--version", version, TEST_SERVER="1", **environment)

    def test_app_update_preserves_server_and_installed_inventory(self):
        self.install_both()
        actions = self.installation / "server-actions"
        actions.unlink()
        settings = self.installation / "config/elsebot.env"
        settings.write_text("ELSEBOT_SERVICE=custom-api\nELSEBOT_MANAGER=systemd\nELSEBOT_AUTOSTART=1\n")
        self.run_installer("--yes", "--app-only", "--no-autostart", "--version", "0.0.2")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        self.assertEqual(self.pointer("server-current"), Path("versions/0.0.1"))
        self.assertEqual(self.pointer("current"), Path("versions/0.0.1"))
        self.assertEqual((self.installation / "config/components").read_text(), "both\n")
        self.assertEqual(settings.read_text(), "ELSEBOT_SERVICE=custom-api\nELSEBOT_MANAGER=systemd\nELSEBOT_AUTOSTART=1\n")
        self.assertFalse(actions.exists(), "app updates must never call the server")
        self.assertEqual((self.installation / "bin/else-api").readlink(), Path("../server-current/bin/else-api"))
        self.assertEqual((self.installation / "bin/else-desktop").readlink(), Path("../app-current/bin/else-desktop"))

    def test_server_update_keeps_app_and_macos_publication(self):
        self.install_both(TEST_DISTRO="macos", TEST_ARCH="aarch64")
        app = self.installation / "Applications/else.bot.app/Contents/MacOS/elsebot"
        original = app.read_bytes()
        app_pointer_time = (self.installation / "app-current").lstat().st_mtime_ns
        desktop_link_time = (self.installation / "bin/else-desktop").lstat().st_mtime_ns
        metadata = self.installation / "config/elsebot.env"
        app_setting = next(line for line in metadata.read_text().splitlines() if line.startswith("ELSEBOT_APP="))
        self.run_installer("--yes", "--server-only", "--version", "0.0.2", TEST_SERVER="1",
                           TEST_DISTRO="macos", TEST_ARCH="aarch64")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.1"))
        self.assertEqual(self.pointer("server-current"), Path("versions/0.0.2"))
        self.assertEqual(self.pointer("current"), Path("versions/0.0.2"))
        self.assertEqual(app.read_bytes(), original)
        self.assertEqual((self.installation / "app-current").lstat().st_mtime_ns, app_pointer_time)
        self.assertEqual((self.installation / "bin/else-desktop").lstat().st_mtime_ns, desktop_link_time)
        self.assertIn(app_setting, metadata.read_text().splitlines())
        self.assertEqual((self.installation / "config/components").read_text(), "both\n")

    def test_legacy_combined_migration_pins_both_before_app_activation(self):
        self.install_both()
        for name in ("app-current", "server-current"):
            (self.installation / name).unlink()
        for binary in ("else-api", "else-desktop"):
            link = self.installation / f"bin/{binary}"
            link.unlink()
            link.symlink_to(f"../current/bin/{binary}")
        target = self.installation / "versions/0.0.1"
        (self.installation / "current").unlink()
        (self.installation / "current").symlink_to(target)
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual(self.pointer("server-current"), target)
        self.assertEqual(self.pointer("app-previous"), target)
        self.assertEqual(self.pointer("current"), target)
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        self.assertEqual((self.installation / "bin/else-api").readlink(), Path("../server-current/bin/else-api"))
        self.assertEqual((self.installation / "bin/else-desktop").readlink(), Path("../app-current/bin/else-desktop"))
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual(self.pointer("server-current"), target, "migration retry must keep the server pinned")

    def test_adding_components_keeps_the_existing_components_version(self):
        self.run_installer("--yes", "--server-only", "--version", "0.0.1", TEST_SERVER="1")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual(self.pointer("server-current"), Path("versions/0.0.1"))
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        self.assertEqual((self.installation / "config/components").read_text(), "both\n")

    def test_unsafe_old_component_installer_is_refused(self):
        self.install_both()
        (self.repo / "install.sh").write_text('if [ "${1:-}" = --help ]; then echo --from-source; exit 0; fi\nexit 73\n')
        self.git("add", "install.sh")
        self.git("commit", "-qm", "old installer")
        self.git("tag", "-f", "v0.0.2")
        result = self.run_installer("--yes", "--app-only", "--version", "0.0.2", success=False)
        self.assertIn("predates component pointers", result.stderr)
        self.assertEqual(self.pointer("server-current"), Path("versions/0.0.1"))
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.1"))
        self.assertFalse((self.installation / "run/install.lock").exists())

    def test_command_consumers_use_their_components_release(self):
        self.install_both()
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        for arguments, expected in ((["version"], "0.0.1"), (["api", "--version"], "else-api 0.0.1"),
                                    (["desktop", "--version"], "else-desktop 0.0.2")):
            result = subprocess.run([str(self.installation / "bin/elsebot"), *arguments],
                                    env=self.environment, capture_output=True, text=True, check=True)
            self.assertEqual(result.stdout.strip(), expected)
        stubs = self.root / "stubs"
        executable(stubs / "systemctl", "#!/bin/sh\nexit 0\n")
        metadata = self.installation / "config/elsebot.env"
        metadata.write_text("ELSEBOT_SERVICE=fixture-api\nELSEBOT_MANAGER=systemd\nELSEBOT_AUTOSTART=0\n")
        subprocess.run([str(self.installation / "bin/elsebot"), "service-install"], check=True,
                       env=dict(self.environment, PATH=f"{stubs}:{os.environ['PATH']}"), capture_output=True)
        unit = self.home / ".config/systemd/user/fixture-api.service"
        self.assertIn(f"ExecStart={self.installation}/server-current/bin/else-api serve", unit.read_text())
        executable(stubs / "plutil", "#!/bin/sh\nexit 0\n")
        metadata.write_text("ELSEBOT_SERVICE=fixture-api\nELSEBOT_MANAGER=launchd\nELSEBOT_AUTOSTART=0\n")
        subprocess.run([str(self.installation / "bin/elsebot"), "service-install"], check=True,
                       env=dict(self.environment, PATH=f"{stubs}:{os.environ['PATH']}"), capture_output=True)
        plist = self.installation / "config/bot.else.fixture-api.plist"
        self.assertEqual(plistlib.loads(plist.read_bytes())["ProgramArguments"],
                         [f"{self.installation}/server-current/bin/else-api", "serve"])

    def test_default_update_still_updates_both_installed_components(self):
        self.install_both()
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.run_installer("--yes", "--version", "0.0.2", TEST_SERVER="1")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        self.assertEqual(self.pointer("server-current"), Path("versions/0.0.2"))

    def test_failed_server_update_restores_each_selected_component_and_rollback(self):
        self.install_both()
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        pointers = {name: self.pointer(name) for name in ("app-current", "server-current", "app-previous", "current")}
        for component in ("--server-only", "--both"):
            with self.subTest(component=component):
                self.run_installer("--yes", component, "--version", "0.0.2", success=False,
                                   TEST_SERVER="1", TEST_FAIL_SETUP="1")
                self.assertEqual({name: self.pointer(name) for name in pointers}, pointers)
                self.assertFalse((self.installation / "server-previous").exists())
        self.assertTrue((self.installation / "versions/0.0.1/bin/else-api").is_file())
        self.assertTrue((self.installation / "versions/0.0.2/bin/else-desktop").is_file())

    def test_prune_retains_all_active_and_previous_component_releases(self):
        self.install_both()
        for version in ("0.0.3", "0.0.4", "0.0.5"):
            (self.repo / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
            self.git("add", "Cargo.toml")
            self.git("commit", "-qm", version)
            self.git("tag", f"v{version}")
            self.assets(version)
        self.run_installer("--yes", "--server-only", "--version", "0.0.2", TEST_SERVER="1")
        for version in ("0.0.3", "0.0.4", "0.0.5"):
            self.run_installer("--yes", "--app-only", "--version", version)
        kept = {path.name for path in (self.installation / "versions").iterdir()}
        self.assertEqual(kept, {"0.0.1", "0.0.2", "0.0.4", "0.0.5"})
        self.assertEqual(self.pointer("server-previous"), Path("versions/0.0.1"))
        self.assertEqual(self.pointer("app-previous"), Path("versions/0.0.4"))

    def test_installation_lock_is_held_across_tagged_installer(self):
        (self.repo / "install.sh").write_text(
            'if [ "${1:-}" = --help ]; then echo --from-source app-current; exit 0; fi\n'
            'test -d "$ELSE_HOME/run/install.lock" || exit 71\n'
            'echo held > "$ELSE_HOME/lock-observed"\n' + HARNESS)
        self.git("add", "install.sh")
        self.git("commit", "-qm", "observe installer lock")
        self.git("tag", "-f", "v0.0.2")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertTrue((self.installation / "lock-observed").is_file())
        lock = self.installation / "run/install.lock"
        self.assertFalse(lock.exists())
        lock.mkdir()
        result = self.run_installer("--yes", "--app-only", "--version", "0.0.1", success=False)
        self.assertIn("another installer holds", result.stderr)
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))

    def test_failed_publication_never_exposes_an_incomplete_version(self):
        self.run_installer(TEST_ACTION="release", ELSE_VERSION="0.0.1")
        result = self.run_installer(success=False, before_action='mv() { return 74; }\n',
                                    TEST_ACTION="release", ELSE_VERSION="0.0.2")
        self.assertEqual(result.returncode, 74)
        self.assertFalse((self.installation / "versions/0.0.2").exists())
        self.assertEqual((self.installation / "current").readlink(), Path("versions/0.0.1"))

    def test_new_version_appears_with_both_binaries_and_profile(self):
        marker = self.root / "partial-version"
        self.run_installer(before_action=r'''
mv() {
    command mv "$@"
    if [ -d "$VERSIONS/0.0.2" ] &&
       { [ ! -f "$VERSIONS/0.0.2/bin/else-desktop" ] || [ ! -f "$VERSIONS/0.0.2/.build-profile" ]; }; then
        touch "$TEST_PARTIAL_VERSION"
    fi
}
''', TEST_ACTION="release", ELSE_VERSION="0.0.2", TEST_PARTIAL_VERSION=str(marker))
        self.assertFalse(marker.exists(), "a version must appear as a complete payload")

    def test_versioned_installer_handoff(self):
        (self.repo / "install.sh").write_text('''
if [ "${1:-}" = --help ]; then echo --from-source app-current; exit 0; fi
printf '%s\\n' "$ELSE_INSTALL_STAGE" > "$TEST_PHASE"
''' + HARNESS)
        self.git("add", "install.sh")
        self.git("commit", "-qm", "installer supporting prebuilt releases")
        self.git("tag", "-f", "v0.0.2")
        phase = self.root / "phase"
        self.run_installer("--yes", "--app-only", "--version", "0.0.2", TEST_PHASE=str(phase))
        self.assertEqual(phase.read_text().strip(), "2")
        self.assertTrue((self.installation / "current/bin/else-desktop").is_file())

    def test_bad_downloads_never_replace_current_installation(self):
        self.run_installer(TEST_ACTION="release", ELSE_VERSION="0.0.1")
        assets = self.root / "releases/download/v0.0.2"
        desktop = assets / release_binaries.archive_name("else-desktop", "0.0.2", "linux-amd64")
        checksums = assets / "SHA256SUMS"
        self.source_toolchain()
        for failure in ("checksum", "missing-checksum", "invalid-checksum", "duplicate-checksum", "wrong-version"):
            with self.subTest(failure=failure):
                self.assets("0.0.2", "0.0.1" if failure == "wrong-version" else None)
                if failure == "checksum":
                    desktop.write_bytes(b"corrupt archive")
                elif failure == "missing-checksum":
                    checksums.write_text("".join(line for line in checksums.read_text().splitlines(True) if desktop.name not in line))
                elif failure == "duplicate-checksum":
                    checksums.write_text(checksums.read_text() + next(line for line in checksums.read_text().splitlines(True) if desktop.name in line))
                elif failure == "invalid-checksum":
                    checksums.write_text("".join(
                        f"invalid  {desktop.name}\n" if desktop.name in line else line
                        for line in checksums.read_text().splitlines(True)))
                self.run_installer(success=False, TEST_ACTION="release", ELSE_VERSION="0.0.2")
                self.assertEqual((self.installation / "current").readlink(), Path("versions/0.0.1"))
                self.assertFalse((self.installation / "versions/0.0.2").exists())
                self.assertEqual(list((self.installation / "versions").glob(".install-*")), [])
                self.assertFalse((self.installation / "build/compiled").exists())

    def test_missing_checksums_or_archive_builds_selected_components(self):
        self.source_toolchain()
        for components in ("app", "server", "both"):
            for missing in ("SHA256SUMS", "else-desktop", "else-api"):
                selected = {"else-api", "else-desktop"} if components == "both" else {
                    "else-api" if components == "server" else "else-desktop"}
                if missing != "SHA256SUMS" and missing not in selected:
                    continue
                with self.subTest(components=components, missing=missing):
                    self.assets("0.0.2")
                    name = missing if missing == "SHA256SUMS" else release_binaries.archive_name(
                        missing, "0.0.2", "linux-amd64")
                    (self.root / "releases/download/v0.0.2" / name).unlink()
                    shutil.rmtree(self.installation / "versions", ignore_errors=True)
                    (self.installation / "build/compiled").unlink(missing_ok=True)
                    self.run_installer("--yes", f"--{components}-only" if components != "both" else "--both",
                                       "--version", "0.0.2", TEST_SERVER="1")
                    self.assertEqual({path.name for path in (self.installation / "versions/0.0.2/bin").iterdir()},
                                     selected)
                    self.assertEqual(set((self.installation / "build/compiled").read_text().split()), selected)
                    packages = (self.root / "packages").read_text().split()
                    self.assertIn("build-essential", packages)
                    self.assertEqual("libgtk-4-dev" in packages, components != "server")

    def test_failed_fallback_build_preserves_current_installation(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.1")
        self.source_toolchain()
        executable(self.installation / "toolchain/nsh-0.10.0/bin/nsh", '#!/bin/sh\n[ "$1" != --version ] || { echo "nsh 0.10.0"; exit; }\necho "build failed" >&2\nexit 1\n')
        (self.root / "releases/download/v0.0.2/SHA256SUMS").unlink()
        result = self.run_installer("--yes", "--app-only", "--version", "0.0.2", success=False)
        self.assertIn("build failed", result.stderr)
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.1"))
        self.assertFalse((self.installation / "versions/0.0.2").exists())
        self.assertEqual(list((self.installation / "versions").glob(".install-*")), [])

    def test_download_access_error_does_not_build_from_source(self):
        self.source_toolchain()
        for legacy in (False, True):
            if legacy:
                self.legacy_download_installer()
            for name in ("SHA256SUMS", "else-desktop-v0.0.2-linux-amd64.tar.gz"):
                with self.subTest(legacy=legacy, asset=name):
                    self.http_errors.clear()
                    self.http_errors[f"/releases/download/v0.0.2/{name}"] = 403
                    self.run_installer("--yes", "--app-only", "--version", "0.0.2", success=False)
                    self.assertFalse((self.installation / "build/compiled").exists())
                    self.assertFalse((self.installation / "versions/0.0.2").exists())

    def test_macos_fallback_packages_the_app_with_nsh(self):
        self.source_toolchain()
        (self.root / "releases/download/v0.0.2/SHA256SUMS").unlink()
        tools = self.root / "tools"
        executable(tools / "xcode-select", "#!/bin/sh\necho /fixture/Xcode\n")
        self.run_installer("--yes", "--app-only", "--version", "0.0.2", TEST_DISTRO="macos",
                           TEST_ARCH="aarch64", PATH=f"{tools}:{os.environ['PATH']}")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        calls = (self.installation / "build/nsh-calls").read_text().split()
        self.assertEqual(calls[:3], ["package", "--target", "macos"])
        # NSH 0.10 leaves a macOS package unsigned unless asked to sign it.
        self.assertEqual(calls[-4:], ["--app-version", "0.0.2", "--sign", "-"])
        app = self.installation / "Applications/else.bot.app/Contents"
        self.assertEqual(plistlib.loads((app / "Info.plist").read_bytes())["CFBundleShortVersionString"], "0.0.2")

    def legacy_download_installer(self):
        (self.repo / "install.sh").write_text('''
if [ "${1:-}" = --help ]; then echo --from-source app-current; exit 0; fi
case " $* " in
    *" --from-source "*) echo source > "$ELSE_HOME/tagged-build-mode" ;;
    *) echo download > "$ELSE_HOME/tagged-build-mode" ;;
esac
''' + HARNESS)
        self.git("add", "install.sh")
        self.git("commit", "-qm", "installer requiring explicit source builds")
        self.git("tag", "-f", "v0.0.2")

    def test_missing_assets_forward_source_build_to_older_tagged_installer(self):
        self.legacy_download_installer()
        self.source_toolchain()
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.assertEqual((self.installation / "tagged-build-mode").read_text().strip(), "download")
        self.assertFalse((self.installation / "build/compiled").exists())
        for missing in ("SHA256SUMS", "else-desktop-v0.0.2-linux-amd64.tar.gz"):
            with self.subTest(asset=missing):
                self.assets("0.0.2")
                (self.root / "releases/download/v0.0.2" / missing).unlink()
                shutil.rmtree(self.installation / "versions", ignore_errors=True)
                self.run_installer("--yes", "--app-only", "--version", "0.0.2")
                self.assertEqual((self.installation / "tagged-build-mode").read_text().strip(), "source")
                self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))

    def test_legacy_probe_only_checks_the_chosen_components(self):
        self.legacy_download_installer()
        self.source_toolchain()
        (self.root / "releases/download/v0.0.2/else-api-v0.0.2-linux-amd64.tar.gz").unlink()
        self.run_installer("--yes", "--version", "0.0.2",
                           before_action='choose_components() { COMPONENTS=app; }\n')
        self.assertEqual((self.installation / "tagged-build-mode").read_text().strip(), "download")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        self.assertFalse((self.installation / "build/compiled").exists())

    def test_older_tagged_installer_does_not_bypass_bad_checksums_for_missing_assets(self):
        self.legacy_download_installer()
        self.source_toolchain()
        assets = self.root / "releases/download/v0.0.2"
        (assets / "else-desktop-v0.0.2-linux-amd64.tar.gz").unlink()
        checksums = assets / "SHA256SUMS"
        checksums.write_text(checksums.read_text().replace(
            next(line.split()[0] for line in checksums.read_text().splitlines()
                 if line.endswith("else-desktop-v0.0.2-linux-amd64.tar.gz")), "invalid"))
        self.run_installer("--yes", "--app-only", "--version", "0.0.2", success=False)
        self.assertFalse((self.installation / "build/compiled").exists())

    def test_unsupported_macos_architecture_is_rejected(self):
        result = self.run_installer("--yes", "--app-only", success=False, TEST_DISTRO="macos")
        self.assertIn("Apple silicon", result.stderr)
        self.assertEqual(self.requests, [])

    def source_toolchain(self):
        toolchain = self.installation / "toolchain/cargo/bin"
        executable(toolchain / "rustc", "#!/bin/sh\necho 'rustc 1.99.1'\n")
        executable(self.installation / "toolchain/nsh-0.10.0/bin/nsh", FAKE_NSH)
        executable(toolchain / "cargo", r'''#!/bin/bash
set -eu
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
mkdir -p "$CARGO_TARGET_DIR/release"
: > "$CARGO_TARGET_DIR/compiled"
while [ "$#" -gt 0 ]; do
    if [ "$1" = -p ]; then
        shift
        printf '#!/bin/sh\necho "%s %s"\n' "$1" "$version" > "$CARGO_TARGET_DIR/release/$1"
        echo "$1" >> "$CARGO_TARGET_DIR/compiled"
    fi
    shift
done
''')

    def test_dev_builds_with_compiler_wrappers(self):
        self.source_toolchain()
        cargo = self.installation / "toolchain/cargo/bin/cargo"
        cargo.write_text(cargo.read_text().replace("set -eu\n", '''set -eu
wrapper="${RUSTC_WRAPPER-${CARGO_BUILD_RUSTC_WRAPPER:-}}"
workspace_wrapper="${RUSTC_WORKSPACE_WRAPPER-${CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER:-}}"
for compiler_wrapper in "$wrapper" "$workspace_wrapper"; do
    if [ -n "$compiler_wrapper" ]; then "$compiler_wrapper"; fi
done
''', 1))
        wrapper = self.root / "compiler-wrapper"
        executable(wrapper, '''#!/bin/sh
if [ "${CARGO_INCREMENTAL:-0}" = 1 ]; then
    echo 'sccache: incremental compilation is prohibited' >&2
    exit 1
fi
echo used >> "$ELSE_HOME/wrapper-calls"
''')
        variables = ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
                     "CARGO_BUILD_RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER")
        for variable in variables:
            self.environment.pop(variable, None)
        for variable in variables:
            with self.subTest(wrapper=variable):
                commit = self.commit_main(variable)
                self.run_installer("--yes", "--server-only", "--channel", "dev", TEST_SERVER="1",
                                   **{variable: str(wrapper)})
                self.assertEqual(self.pointer("server-current"), Path(f"versions/dev-{commit}"))
        self.assertEqual((self.installation / "wrapper-calls").read_text().split(), ["used"] * len(variables))

    @unittest.skipUnless(shutil.which("cargo") and shutil.which("rustc"), "Rust toolchain required")
    def test_dev_build_with_inherited_cargo_config_wrapper(self):
        source = self.home / "source"
        (source / "src").mkdir(parents=True)
        (source / "src/main.rs").write_text("fn main() {}\n")
        (source / "Cargo.toml").write_text('[package]\nname = "else-api"\nversion = "0.0.1"\nedition = "2021"\n')
        (source / "Cargo.lock").write_text('version = 4\n[[package]]\nname = "else-api"\nversion = "0.0.1"\n')
        wrapper = self.home / "compiler-wrapper"
        executable(wrapper, '''#!/bin/sh
if [ "${CARGO_INCREMENTAL:-0}" = 1 ]; then
    echo 'sccache: incremental compilation is prohibited' >&2
    exit 1
fi
echo used >> "$ELSE_HOME/wrapper-calls"
exec "$@"
''')
        config = self.home / ".cargo/config.toml"
        config.parent.mkdir()
        config.write_text(f'[build]\nrustc-wrapper = "{wrapper}"\n')
        cargo_home = self.installation / "toolchain/cargo"
        (cargo_home / "bin").mkdir(parents=True)
        (cargo_home / "bin/cargo").symlink_to(shutil.which("cargo"))
        destination = self.installation / "bin"
        destination.mkdir()
        environment = dict(self.environment, TEST_SOURCE=str(source),
                           TEST_RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")))
        for variable in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER",
                         "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", "CARGO_INCREMENTAL"):
            environment.pop(variable, None)
        result = subprocess.run(["bash", "-c", '''
source "$TEST_INSTALLER"
SRC="$TEST_SOURCE"
RUSTUP_HOME="$TEST_RUSTUP_HOME"
ensure_rust() { :; }
build_release dev-0000000000000000000000000000000000000000 "$ELSE_HOME" else-api
'''], env=environment, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((destination / "else-api").is_file())
        self.assertTrue((self.installation / "wrapper-calls").is_file(), "Cargo must use the inherited wrapper")

    def commit_main(self, message, path="notes", text=None):
        file = self.repo / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text or message)
        self.git("add", "-A")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD").stdout.strip()

    def test_a_dev_build_is_named_after_the_branch_it_tops(self):
        self.source_toolchain()
        main = self.commit_main("on main")
        result = self.run_installer("--yes", "--app-only", "--channel", "dev")
        self.assertIn(f"checked out main@{main[:7]}", result.stdout)

        self.git("checkout", "-qb", "t3/feature")
        feature = self.commit_main("on a feature branch")
        result = self.run_installer("--yes", "--app-only", "--version", f"dev-{feature}")
        self.assertIn(f"checked out t3/feature@{feature[:7]}", result.stdout)
        self.assertNotIn("main@", result.stdout)

    def test_dev_channel_builds_each_main_commit_and_is_remembered(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.source_toolchain()
        first = self.commit_main("first")
        self.requests.clear()
        self.run_installer("--yes", "--app-only", "--channel", "dev")
        self.assertEqual(self.pointer("app-current"), Path(f"versions/dev-{first}"))
        self.assertEqual(self.pointer("app-previous"), Path("versions/0.0.2"))
        self.assertEqual((self.installation / "config/update-channel").read_text(), "dev\n")
        self.assertEqual((self.installation / "build/compiled").read_text().split(), ["else-desktop"])
        self.assertIn("build-essential", (self.root / "packages").read_text().split())
        self.assertEqual(self.requests, [], "dev builds never download release binaries")

        (self.installation / "build/compiled").unlink()
        self.run_installer("--yes", "--app-only")
        self.assertFalse((self.installation / "build/compiled").exists(), "the installed commit is not rebuilt")

        second = self.commit_main("second")
        self.run_installer("--yes", "--app-only")
        self.assertEqual(self.pointer("app-current"), Path(f"versions/dev-{second}"))
        self.assertEqual(self.pointer("app-previous"), Path(f"versions/dev-{first}"))

        self.run_installer("--yes", "--app-only", "--channel", "stable")
        self.assertEqual(self.pointer("app-current"), Path("versions/0.0.2"))
        self.assertEqual((self.installation / "config/update-channel").read_text(), "stable\n")

    def test_desktop_installs_a_dev_build_by_commit(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.source_toolchain()
        commit = self.commit_main("pinned")
        self.commit_main("newer")
        self.run_installer("--yes", "--app-only", "--version", f"dev-{commit}")
        self.assertEqual(self.pointer("app-current"), Path(f"versions/dev-{commit}"))
        self.assertFalse((self.installation / "config/update-channel").exists(), "a pinned build keeps the channel")
        self.run_installer("--yes", "--app-only", "--version", "dev-0123", success=False)

    def test_dev_server_update_backs_up_only_when_main_adds_a_migration(self):
        self.install_both("0.0.2")
        self.source_toolchain()
        quiet = self.commit_main("no migration")
        self.run_installer("--yes", "--server-only", "--channel", "dev", TEST_SERVER="1")
        self.assertEqual(self.pointer("server-current"), Path(f"versions/dev-{quiet}"))
        self.assertFalse((self.installation / f"logs/backup-before-dev-{quiet}.log").exists())
        self.assertIn("python3", (self.root / "packages").read_text().split(), "dev guest images hash with Python")
        migrating = self.commit_main("migration", "apps/api/migrations/0001_example.sql", "select 1;\n")
        self.run_installer("--yes", "--server-only", TEST_SERVER="1")
        self.assertEqual(self.pointer("server-current"), Path(f"versions/dev-{migrating}"))
        self.assertTrue((self.installation / f"logs/backup-before-dev-{migrating}.log").exists())

    def tag_channelless_installer(self, version):
        (self.repo / "install.sh").write_text(
            'if [ "${1:-}" = --help ]; then echo --from-source app-current without binaries yet; exit 0; fi\n'
            'echo "$*" > "$ELSE_HOME/old-installer-args"\n')
        (self.repo / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
        self.git("add", "-A")
        self.git("commit", "-qm", version)
        self.git("tag", f"v{version}")

    def test_a_release_before_the_dev_channel_never_replaces_a_dev_build(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.source_toolchain()
        commit = self.commit_main("dev")
        self.run_installer("--yes", "--app-only", "--channel", "dev")
        self.tag_channelless_installer("0.0.3")
        result = self.run_installer("--yes", "--app-only", "--channel", "stable", success=False)
        self.assertIn("predates the dev channel", result.stderr)
        self.assertEqual(self.pointer("app-current"), Path(f"versions/dev-{commit}"))
        self.assertEqual((self.installation / "config/update-channel").read_text(), "dev\n")
        head = subprocess.run(["git", "-C", self.installation / "src", "rev-parse", "HEAD"],
                              capture_output=True, text=True, check=True).stdout.strip()
        self.assertEqual(head, commit, "the dev installer stays in place for the next update")
        self.assertFalse((self.installation / "old-installer-args").exists())

    def test_a_release_before_the_dev_channel_still_saves_the_channel(self):
        self.run_installer("--yes", "--app-only", "--version", "0.0.2")
        self.tag_channelless_installer("0.0.3")
        self.run_installer("--yes", "--app-only", "--channel", "stable")
        self.assertNotIn("--channel", (self.installation / "old-installer-args").read_text())
        self.assertEqual((self.installation / "config/update-channel").read_text(), "stable\n")

    def test_explicit_source_build_skips_downloads(self):
        self.source_toolchain()
        self.run_installer("--yes", "--app-only", "--from-source", "--version", "0.0.2")
        self.assertTrue((self.installation / "build/compiled").is_file())
        self.assertIn("build-essential", (self.root / "packages").read_text().split())
        self.assertEqual(self.requests, [])

    def test_source_install_runs_the_legacy_release_policy(self):
        marker = self.root / "legacy-policy"
        (self.repo / "install.sh").write_text('''
if [ "${1:-}" = --help ]; then echo --server-only; exit 0; fi
for argument in "$@"; do
    if [ "$argument" = --from-source ]; then exit 77; fi
done
test "$ELSE_INSTALL_STAGE" = 2
printf 'legacy database and service policy' > "$TEST_LEGACY_POLICY"
''')
        self.git("add", "install.sh")
        self.git("commit", "-qm", "legacy release policy")
        self.git("tag", "-f", "v0.0.2")
        self.source_toolchain()
        for arguments in (("--yes", "--app-only", "--version", "0.0.2"),
                          ("--yes", "--app-only", "--from-source", "--version", "0.0.2"), ("--from-source",)):
            with self.subTest(arguments=arguments):
                marker.unlink(missing_ok=True)
                self.run_installer(*arguments, ELSE_VERSION="0.0.2", TEST_LEGACY_POLICY=str(marker))
                self.assertTrue(marker.is_file(), "the tagged installer's policy must run")
                self.assertEqual(marker.read_text(), "legacy database and service policy")
        self.assertEqual(self.requests, [])


if __name__ == "__main__":
    unittest.main(verbosity=2)

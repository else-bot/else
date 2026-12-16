# Verify the native desktop

The desktop is the NSH app in `apps/desktop`: TSX on NSH 0.10.0 (the
`NSH_VERSION` that `install.sh` pins) with Rust modules from `crates/native`
and `crates/native-desktop`. It is not a Cargo binary. Package it with
[`scripts/package-desktop.sh`](../../../scripts/package-desktop.sh), which
finds or fetches the pinned CLI, runs `nsh package` for this machine, and
prints the runner:

```sh
cargo build --workspace --locked --bins          # else-api
scripts/package-desktop.sh                       # prints the runner path
```

- macOS: `.else-dev/desktop-package/else.bot.app/Contents/MacOS/elsebot`.
- Linux: `.else-dev/desktop-package/else.bot/elsebot`.

The runner reads `nsh/` beside it and, on macOS, is signed with its bundle:
copy the whole bundle or directory, never the runner alone. Pass the runner to
`verify.py --desktop-binary`, which runs it in place with the session's
`ELSE_API_URL`, `ELSE_OWNER_TOKEN_FILE` and a scratch
`ELSE_DESKTOP_CONFIG_FILE`. These variables hide any installed else.bot, so
the welcome card offers only the session's server.

`nsh run` (what `scripts/dev.py desktop` uses) is the development session
with hot reload. Only such a session can be driven with `nsh test --attach`
(macOS and Linux, from the same machine); a packaged runner cannot. See
[Drive a development session](#drive-a-development-session).

## macOS arm64

For automated computer use, follow [the Lume workflow](lume.md). It gives each
run its own background macOS VM and guest-side input driver. Use that workflow
when the owner is using the host desktop or several worktrees need native input
at the same time. Never point the host computer-use driver at these checks.

### Run a human-operated host session

From your own terminal, start an owned API and desktop. The output directory
must be new.

```sh
python3 .agents/skills/verify-else/verify.py --session mac-ui \
    --backend process --output target/verification/mac-ui \
    --api-binary target/debug/else-api \
    --desktop-binary .else-dev/desktop-package/else.bot.app/Contents/MacOS/elsebot \
    --fixture-provider --welcome
```

The helper creates a private API HOME, database and desktop profile, and runs
the packaged runner in place. `desktop-process.json` records its PID and path.
Repackaging replaces that bundle, so package into a separate output directory
(`scripts/package-desktop.sh /new/dir`) while a session runs. The bundle keeps
the app's identifier `bot.else.desktop`, so macOS state kept per app outside
the private HOME (preferences, keychain prompts) is shared with an installed
else.bot. Use [the Lume workflow](lume.md) when that matters. The helper never
installs the app or a service, and it opens a window on the host: run it only
when you operate the host desktop yourself.

Use that exact window when manually operating the host session.
Choose **Connect locally**. With `--welcome`, complete onboarding through
the actual screen. Without it, the helper seeds onboarding as a fixture.
The generated server address and key are already loaded in the local card.

`--fixture-provider` supplies [fake-codex.py](fake-codex.py) through the real
Codex adapter. Its private auth file contains only `{}`. No provider account
or network request is involved. It streams `Fixture reply ✓ from the desktop
composer.`; `[ui:slow]` spaces its chunks 4 s apart. It accepts `turn/steer`,
so a follow-up joins a running reply, and answers `codex debug models` with a
three-model catalog. Send `[ui:hang]` for a turn that waits until Stop work. The fixture
also accepts `[ui:question]` for an A/B card, `[ui:single]` for five choices
with exactly one answer, and `[ui:multiple]` for five checkbox choices.
Click one option on the single-answer card to submit it immediately.
Send `[ui:permission]` to request a scoped Tailscale approval for `SSH host omarchy-m1`.
Choose **Always allow** and check the saved task through the permissions API.
The fixture requests approval but never runs SSH or changes Tailscale.
Send `[ui:secret]` for a `fixture-smtp` secret request with two fields; a
save shows up in `GET /v1/task-secrets`.
Send `[ui:delegate-blocked] BOT_ID` to hand that bot a task it reports as
blocked: a pending owner notice on its turn, with **Mark handled** and **Reply**.
Send `[ui:skill]` for a skill install card for Anthropic's public
`brand-guidelines` skill with one key, `BRAND_API_KEY`. The API fetches it
from GitHub, so this one needs network. Once installed, a repeat fails with
`ALREADY_INSTALLED` until `DELETE /v1/settings/skills/brand-guidelines`.
For an MCP sign-in, run `python3 -u apps/api/tests/fixtures/mcp_oauth.py`
(it prints its base URL), then send `[ui:mcp-connect] BASE_URL`: the bot
installs that OAuth MCP and asks to connect it. The fixture's `/test` lists
the register, authorize and token calls. To ask again after connecting,
`DELETE /v1/bots/{id}/mcp/oauth-fixture/connection`.
Send `[ui:social-telegram]`, `[ui:social-discord]` or `[ui:social-whatsapp]`
for a social setup card. A made-up token is refused by the platform, and
WhatsApp shows a live pairing code that only a real account can scan.
Send `[ui:webhook]` for a webhook trigger named Deploy finished.
Select choices and click **Done** to submit the checklist.
Reply in chat to close a pending card without a button selection. The fixture
proves the application's protocol, streaming, and cancellation behavior. It
does not establish provider authentication, tools, or model quality.

Probe the owned session from another terminal. Use the same output directory.

```sh
python3 .agents/skills/verify-else/verify.py --backend process \
    --probe mac-ui --output target/verification/mac-ui --path /v1/bots
```

Capture the connection editor, greeting, intermediate streamed text, stopped
turn, settings save, settings collapse, category dialog, and committed drag.
Use `/v1/bots/{id}/conversation` to check actual composer input and the final
turn status. Check `/v1/bots` for saved names and category IDs. Never substitute
API creation for a failed desktop gesture.

Close the verification app or interrupt its foreground helper. The helper
stops its API and removes disposable data. Screenshots, API transcripts, and
logs remain in the output directory. Its session manifest then becomes stale
and probes must refuse it.

## Linux

Supported hosts are Linux amd64 and arm64 with GTK 4.14 or later and
WebKitGTK 6.0: Debian 13, Ubuntu 24.04 or newer, Arch. Debian 12 and Ubuntu
22.04 ship an older GTK and can run only the server. Native architecture only.

### Build

Install the build packages, as `install.sh --from-source` does:

```sh
sudo apt-get install -y build-essential pkg-config clang libgtk-4-dev libwebkitgtk-6.0-dev
# Arch: sudo pacman -S --needed base-devel pkgconf clang gtk4 webkitgtk-6.0
cargo build --workspace --locked --bins
scripts/package-desktop.sh
```

`package-desktop.sh` uses `~/.nsh-0.10.0/bin/nsh` (or `NSH`, or the
installer's `~/.else/toolchain/nsh-0.10.0`); when none reports 0.10.0 it
downloads the release archive and checks it against `install.sh`'s
`NSH_SHA256_*`. The `nsh` on a stale PATH may be another version: the script
ignores it. The result is `.else-dev/desktop-package/else.bot/` with the
`elsebot` runner, `nsh/`, a `.desktop` file and its icon. `file` must report
the host architecture for `else-api` and `elsebot`.

### Run against a development API

With a display of your own (never from inside an agent's omabox guard), two
terminals in this checkout:

```sh
scripts/dev.py api --session linux-ui
scripts/dev.py desktop --session linux-ui \
    --desktop-binary .else-dev/desktop-package/else.bot/elsebot
```

Without `--desktop-binary`, `dev.py desktop` runs `nsh run App.tsx --target
linux` from `apps/desktop` with hot reload instead. For agent-driven GUI work
on an omabox host, `scripts/dev.py run --desktop-binary
.else-dev/desktop-package/else.bot/elsebot` starts the API and this runner in
a new isolated box, mounting the package directory read-only, and prints the
box, the window address and the `omabox shot`/`keys` commands. The window
class is `bot.else.desktop`. The [visual fixtures](../../../scripts/visual-desktop/README.md)
build on that for a seeded 24-screenshot set.

### Containers without omabox

Use a Debian 13 or Ubuntu 24.04 arm64 or amd64 image with the build packages
above, a filtered source snapshot at `/src` and a private build cache at
`/cache`, as `scripts/test-e2e.py` does. Never mount the host display or
provider homes. Build inside the container with
`CARGO_TARGET_DIR=/cache/build`, then package with
`scripts/package-desktop.sh /cache/desktop-package`.

Inside the owned container, install the display tools:

```sh
apt-get install -y xvfb openbox xdotool imagemagick dbus-x11 x11-utils at-spi2-core libgl1-mesa-dri fonts-dejavu-core
```

Create a mode-0700 runtime directory, then start a private display, a session
bus and a window manager. Mesa's llvmpipe renders GTK when there is no GPU.

```sh
mkdir -m 700 /tmp/else-ui-runtime
export XDG_RUNTIME_DIR=/tmp/else-ui-runtime DISPLAY=:99 GDK_BACKEND=x11
Xvfb :99 -screen 0 1440x1000x24 -nolisten tcp &
openbox &
dbus-run-session -- python3 /src/.agents/skills/verify-else/verify.py --session linux-ui \
    --backend process --output /tmp/else-ui-evidence \
    --api-binary /cache/build/debug/else-api \
    --desktop-binary /cache/desktop-package/else.bot/elsebot --fixture-provider --welcome
```

Take screenshots with `import -window root /tmp/else-ui-evidence/NAME.png`
and send input with `xdotool` (`search --class bot.else.desktop`, then
`windowactivate`, `mousemove`, `click`, `type`, `key ctrl+shift+g`). GTK
exposes its widgets to AT-SPI on the session bus, so labelled controls can be
found by name instead of coordinates. Inspect a fresh screenshot before every
coordinate action. Copy evidence to the host before removing only the
container you created. Software rendering proves input and layout, not GPU
behavior.

## Drive a development session

On macOS and Linux, `nsh test --attach` drives the window of a running
`nsh run` session (not a packaged runner) with the same steps and queries as
`nsh test`. Run it in `apps/desktop` or name the entry
(`nsh test apps/desktop/App.tsx --attach`); elsewhere it stops at once with
`no App.tsx in <dir>`. `--attach=PORT` picks a session by port. `app.type`
takes a selector and the text: `app.type("Name", "hello")`.

```sh
export PATH=$HOME/.nsh-0.10.0/bin:$PATH
cd apps/desktop
ELSE_API_URL=... ELSE_OWNER_TOKEN_FILE=... ELSE_DESKTOP_CONFIG_FILE=/tmp/me/desktop.json \
    nsh run App.tsx --target macos &
echo 'console.log(app.texts()); await app.press("Connect locally"); await app.screenshot("/tmp/me/now.png")' |
    nsh test --attach
```

`scripts/dev.py desktop --session NAME` starts that session with the right
variables. `nsh run` opens a real window on this Mac, so use it only when you own
the screen; agents verifying in the
background use [Lume](lume.md). On Linux, run the session in an omabox and
attach from inside it (`nsh run App.tsx --target linux`), or use the
container drivers above.

## Real computers

Container application tests use fake VM boundaries. Docker on this Mac does
not expose `/dev/kvm` to the Ubuntu worker. Run real Microsandbox checks on
the macOS host with Hypervisor.framework or on Linux with working KVM.

The live `computers_live` target owns its runtime homes and needs the current
`else-guest:2` Docker image. On macOS, use a short temporary directory because
Microsandbox's Unix socket path must fit the platform limit.

```sh
TMPDIR=/tmp ELSE_LIVE_VM=1 cargo test --workspace --locked --test computers_live -- --test-threads 1 --nocapture
```

Keep this result separate from offline or container coverage. Report missing
virtualization, image, or runtime prerequisites as unavailable, never passed.

### Check production close actions in a Lume guest

After publishing an installation bundle and starting its disposable launchd API,
run this check with the host's pinned Lume client environment. Substitute the
owned run directory, guest app path, and fixture service label.

```sh
.else-dev/lume-client/bin/python scripts/test-macos-launch.py \
    --run RUN \
    --app /Users/lume/Applications/else.bot.app \
    --service bot.else.YOUR_FIXTURE_SERVICE \
    --output target/verification/production-close
```

The check launches the installed bundle for each action. Cmd+W, the Close Window
menu item, and Cmd+Q must each end the desktop process while the same API PID
survives. It preserves screenshots, action records, and results. It requires an
existing owned Lume guest and never sends input to the host desktop. This check
covers close actions only. Finder, pinned Dock launch, installed PATH commands,
startup, updates, and credential isolation need separate production journeys.

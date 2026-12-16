# else.bot desktop

The desktop app for macOS and Linux, in TSX on [NSH](https://nsh.dev)
0.10.0, on the client layer it shares with the iOS app, `crates/native`
(`else-native`), and the desktop-only OS glue in `crates/native-desktop`
(`else-native-desktop`). It replaced the GPUI app (else-bot/else#827,
step 4) and keeps its look, its wording, its bundle identifier
(`bot.else.desktop`) and its files, so an installation updated from the
GPUI app keeps its saved servers and keys.

- `App.tsx`: the window (1100×720, at least 640×420, the app's own title
  bar under the macOS traffic lights), the connect screen while no server
  is saved, else the shell; the application menu.
- `app/store.ts`: what the window decides (the selected bot, the details
  panel, find, the dialog shown, the keyboard focus) and the commands the
  menu, the shortcuts and the buttons share.
- `app/ui/`: the styled controls (Button, IconButton, Field, Dialog,
  Switch, Icon, text roles). Features use these, never `nsh/base` styles.
- `app/pages/`: Connect (this computer's server card, or a server
  elsewhere) and the Shell (sidebar, conversation, details).
- `app/local.ts`: the server on this computer (`else-native-desktop`'s
  `Local`): what the launch found, the card's attempt to connect to it or
  start it through the installation's `bin/elsebot start`, and saving it.
- `app/settings/UpdatesPane.tsx`: Settings › Updates for the app, the local
  server or a saved server (`else-native-desktop`'s `Updates`).
- `app/components/`: the sidebar, the conversation (transcript, composer,
  find bar, waits tray, files, mail), the dialogs (New Bot, Edit Bot,
  Category, Move to Category).
- `app/cards/`: the cards a bot waits on the owner with.
- `app/panels/`: the details panel and the views it opens (model, rules,
  a version, a routine).
- `theme.json`: Quiet Light and Midnight, the GPUI app's palettes, following
  the system appearance.
- `assets/icons/`: the Lucide icons `app/ui/Icon.tsx` names; `icon.png` is
  the app icon `nsh package` puts in the bundle and the Linux desktop entry.

Servers are kept in the desktop registry (`desktop.servers.json` beside
the profile path) where the GPUI app kept them: the app calls
`Session.useRegistry(await Session.desktopProfile())` before `resume`, so
an upgrade keeps every saved server and key. When the saved server is the
installation's own, opening the app starts it again. On macOS closing the
window hides the app; the Dock icon shows it again.

## Run and check

```sh
export PATH=$HOME/.nsh-0.10.0/bin:$HOME/.cargo/bin:$PATH
nsh check App.tsx && nsh build && nsh test
ELSE_DESKTOP_CONFIG_FILE=/tmp/else-desktop/desktop.json nsh run App.tsx --target macos
```

Point `ELSE_DESKTOP_CONFIG_FILE` at a scratch profile (in a directory only
you can access) when trying it against a development server, so your
installed app's servers stay as they are. Any of `ELSE_API_URL`,
`ELSE_OWNER_TOKEN(_FILE)`, `OWNER_TOKEN_FILE`, `ELSE_DATA_DIR` or
`ELSE_DESKTOP_CONFIG_FILE` hides the installation: a loopback
`ELSE_API_URL` is offered on the card (connect only), any other fills in
the remote form. To try the card against a fake installation, point
`ELSE_HOME` at it instead (never at `~/.else`).

## Release and installation

The release workflow packages the app with `nsh package --app-version
X.Y.Z` (the NSH CLI is pinned by version and checksum) into
`else-desktop-vX.Y.Z-<platform>.tar.gz`:

- macOS arm64: `else.bot.app`, signed ad hoc, its runner
  `Contents/MacOS/elsebot`. The app is not notarized.
- Linux amd64 and arm64: the `else.bot` directory (the `elsebot` runner,
  `nsh/` with the app's bytecode and `app.json`, the desktop entry and
  icon), built on Ubuntu 24.04. It needs GTK 4.14 or later and WebKitGTK
  6.0 (Debian 13, Ubuntu 24.04, Arch); the installer refuses the app on
  older systems.

The installer unpacks the app into `versions/X.Y.Z/app/` and writes
`versions/X.Y.Z/bin/else-desktop`, a launcher that answers `--version`
with the version the app names (its `Info.plist` or `nsh/app.json`) and
runs it. `elsebot desktop` opens the published `else.bot.app` on macOS and
runs the launcher with `ELSE_HOME` on Linux. On macOS,
`scripts/macos_app.py` copies the bundle to `~/Applications/else.bot.app`
(or `$ELSE_HOME/Applications` for another installation), adds
`Contents/Resources/installation.json` naming the installation, and signs
the copy ad hoc again; the app finds its installation from that marker
when Finder or the Dock opens it. A source build (`--from-source`, the
dev channel) installs the pinned NSH CLI into the installation's
toolchain and runs the same `nsh package`.

The app takes no command-line arguments. `scripts/dev.py desktop` runs it
with `nsh run` against a development session's API.

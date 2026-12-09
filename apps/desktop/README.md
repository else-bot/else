# else.bot desktop (NSH)

The desktop app rewritten in TSX on [NSH](https://nsh.dev) 0.8.1, on the
shared client layer `crates/native` (`else-native`), as the iOS app is
(else-bot/else#827, step 4). It lives here until it reaches parity with
the GPUI app in `apps/desktop`, which keeps shipping until then; it then
moves into `apps/desktop`.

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

Servers are kept in the desktop registry (`desktop.servers.json` beside
the profile path) that the GPUI app keeps them in: the app calls
`Session.useRegistry(await Session.desktopProfile())` before `resume`, so
an upgrade keeps every saved server and key. When the saved server is the
installation's own, opening the app starts it again. On macOS closing the
window hides the app; the Dock icon shows it again.

## Run and check

```sh
export PATH=$HOME/.nsh-0.8.1/bin:$HOME/.cargo/bin:$PATH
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

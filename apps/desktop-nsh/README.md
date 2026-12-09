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
- `app/pages/`: Connect and the Shell (sidebar, conversation, details).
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
an upgrade keeps every saved server and key.

## Run and check

```sh
export PATH=$HOME/.nsh-0.8.1/bin:$HOME/.cargo/bin:$PATH
nsh check App.tsx && nsh build && nsh test
ELSE_DESKTOP_CONFIG_FILE=/tmp/else-desktop/desktop.json nsh run App.tsx --target macos
```

Point `ELSE_DESKTOP_CONFIG_FILE` at a scratch profile (in a directory only
you can access) when trying it against a development server, so your
installed app's servers stay as they are.

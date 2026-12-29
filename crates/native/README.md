# else-native

The client layer of else.bot's [NSH](https://nsh.dev) apps (`apps/mobile`
and `apps/desktop`). It is an nshm the TSX screens import as
`else-native`: the state and the requests stay in Rust, with the logic and
wording of every screen, and TSX lays them out.

- `src/server.rs`, `src/api.rs`, `src/session.rs`, `src/conversation.rs`
  and `src/bots.rs`: saved servers, the shared HTTP and WebSocket client,
  the connected server's state, and what chats and the bot list show.
- `src/tsx.rs`: what TSX imports from `else-native`. The `Session` module
  lists, checks, adds, switches and removes servers; gives the link, the
  bots and the bot list (sections as the desktop's sidebar lays them out,
  its search and folded sections) as accessors; and marks bots read,
  mutes and deletes them.
- `src/room/` (`Chats`, `Cards`): an open chat per bot, counted by its
  pages: the transcript, the composer, uploads, reactions, retries, and
  each card's state by the card's key, one file per kind of card in
  `src/room/cards/` (their wording in `src/asks/`).
- `src/screens/` (`Details`, `BotRules`, `BotRoutines`, `BotModel`,
  `BotForms`, `Categories`, `Search`, `Mail`, `Waits`): the other screens.
  `src/scopes.rs` keeps what a page opened in Rust, counted by its pages,
  and `src/forms.rs` keeps a form's state while its page shows.
- `src/avatar.rs`: bot avatars, drawn in Rust; TSX places them as
  `<BotAvatar shape color size />`. `QrCode` draws WhatsApp's pairing code.
- TSX calls that touch the state take `ModuleCx` or are `async`, so TSX
  gets a Promise: NSH runs signals only there.
- The server in use owns its live connection, the bot list's loads and
  what it holds (`spawn_held`): they start when it is opened and end when
  another one is used or it is removed. Open chats, forms and details
  pages close with it too. A request TSX made (a mute, a delete) runs to
  its end, but nothing it does afterwards reaches a server no longer in
  use, and errors leave out the owner key of every server used.
- `ts/session.ts`: shared TSX, imported as `else-native/session`. It has
  the `link`, `bots` and `botList` accessors (TSX signals that follow the
  Rust ones once `ready` resolves, since dev builds have no top-level
  await), `follow` for any Rust accessor that arrives as a Promise, and
  the connect form's logic (`connectForm()`).
- `ts/scope.ts`: shared TSX, imported as `else-native/scope`: `useScope`,
  which opens what a page keeps open in Rust (a chat, a form, a details
  lease) with the page and closes it when the page goes.

Servers are saved in one of two stores. The phone keeps them in NSH
storage with each owner key in the Keychain; off iOS, and on iOS builds
without a Keychain group (the simulator), the key falls back to NSH
storage, which TSX can read too. The desktop app instead calls
`Session.useRegistry(await Session.desktopProfile())` before `resume`:
its servers then live in the desktop's registry (`desktop.servers.json`
beside the profile path, owner-only, written atomically), the file the
GPUI desktop app kept them in (`else_client::registry`), so an upgrade
from it keeps every server, its key, id and name.

It stays out of the root workspace because NSH builds it for the apps
that use it.

## Check

Use rustup's cargo (`export PATH=$HOME/.cargo/bin:$PATH`) and NSH 0.11.0 or
newer.

```sh
cd crates/native
cargo clippy --all-targets -- -D warnings
cargo test
cd tests/tsx && nsh test    # the TSX exports, headless
```

# else-native

The client layer of else.bot's [NSH](https://nsh.dev) apps. It is an
nshm: Rust screens use it as a crate (`apps/mobile`), and TSX screens
import it as `else-native`. The state stays in Rust, so both kinds of
screens read the same signals.

- `src/server.rs`, `src/api.rs`, `src/session.rs`, `src/conversation.rs`
  and `src/bots.rs`: saved servers, the shared HTTP and WebSocket client,
  the connected server's state, and what chats and the bot list show.
- `src/tsx.rs`: what TSX imports from `else-native`. The `Session` module
  lists, checks, adds, switches and removes servers; gives the link, the
  bots and the bot list (sections as the desktop's sidebar lays them out,
  its search and folded sections) as accessors; and marks bots read,
  mutes and deletes them.
- `src/avatar.rs`: bot avatars, drawn in Rust for both apps; TSX places
  them as `<BotAvatar shape color size />`.
- TSX calls that touch the state take `ModuleCx` or are `async`, so TSX
  gets a Promise: NSH runs signals only there.
- The server in use owns its live connection, the bot list's loads and
  what the Rust screens hold (`spawn_held`): they start when it is opened
  and end when another one is used or it is removed. A request TSX made
  (a mute, a delete) runs to its end, but nothing it does afterwards
  reaches a server no longer in use.
- `ts/session.ts`: shared TSX, imported as `else-native/session`. It has
  the `link`, `bots` and `botList` accessors (TSX signals that follow the
  Rust ones once `ready` resolves, since dev builds have no top-level
  await) and the connect form's logic (`connectForm()`).

Off iOS, and on iOS builds without a Keychain group (the simulator), the
owner key falls back to NSH storage, which TSX can read too. The desktop
app needs its own secure store before it ships on this layer.

It stays out of the root workspace, as `apps/mobile` does, because NSH
builds it for the apps that use it.

## Check

Use rustup's cargo (`export PATH=$HOME/.cargo/bin:$PATH`) and NSH 0.8.1 or
newer.

```sh
cd crates/native
cargo clippy --all-targets -- -D warnings
cargo test
cd tests/tsx && nsh test    # the TSX exports, headless
```

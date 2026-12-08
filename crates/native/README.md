# else-native

The client layer of else.bot's [NSH](https://nsh.dev) apps. It is an
nshm: Rust screens use it as a crate (`apps/mobile`), and TSX screens
import it as `else-native`. The state stays in Rust, so both kinds of
screens read the same signals.

- `src/server.rs`, `src/api.rs`, `src/session.rs`, `src/conversation.rs`
  and `src/bots.rs`: saved servers, the shared HTTP and WebSocket client,
  the connected server's state, and what chats and the bot list show.
- `src/tsx.rs`: what TSX imports from `else-native`. The `Session` module
  lists, adds, switches and removes servers, starts the live connection
  (`follow()`), and gives the link and the bot list as accessors.
- `ts/session.ts`: shared TSX, imported as `else-native/session`. It has
  the `link` and `bots` accessors and the connect form's logic
  (`connectForm()`).

It stays out of the root workspace, as `apps/mobile` does, because NSH
builds it for the apps that use it.

## Check

```sh
cd crates/native
cargo clippy --all-targets -- -D warnings
cargo test
cd tests/tsx && nsh test    # the TSX exports, headless (NSH 0.8.1 or newer)
```

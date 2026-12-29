# else.bot for iOS (alpha)

A phone client for an else.bot server that runs elsewhere: a home machine,
a VPS, or the laptop next to you. It never runs a server or bots itself.

Built with [Native Shell](https://nsh.dev) (NSH): the screens are TSX
(`App.tsx`, `app/`), drawn by NSH as UIKit views, on `else-native`
(`crates/native`), the Rust client layer shared with the desktop. The API
types come from `crates/wire`, shared with the server and the desktop app.

## What works

- Connect with the server's address and owner key, checked before they
  are saved.
- The bot list, ordered like Messages. Bots waiting on you come first,
  then newest first. Shows unread dots, "Working…", and previews.
  Pull to refresh.
- Create a bot with Compose: a name, its avatar's shape and color, and
  its provider and model. Avatars are drawn from the same shapes as the
  desktop's. Left at the server's defaults, the bot keeps following them.
- Tap the info button in a chat for the bot's details, as the desktop's
  right panel shows them: its model, rules, routines, reminders, what it
  is watching, and what wakes it. They follow the bot's live updates.
  Model there changes its provider, model, reasoning and speed; a
  provider the server cannot run shows why instead of its models.
- A chat per bot. Replies render as Markdown and stream in live over the
  WebSocket. Older pages load as you scroll up. Send a message, or stop a
  reply that is running.
- Send photos and files with a message, up to 8 of 10 MB each. Photos you
  sent show in the chat; tap a file to open or save it.
- Reply to a message from its long-press menu or by swiping it, react to
  the bot's, or copy it. Mention a bot with "@" and pick it.
- Search a chat and open a match among its neighbours. Read the email that
  woke a bot, and open its attachments.
- Answer a bot’s question with one tap. Review a draft, edit its text, then Discard it
  or Send it after a confirmation. Settled ones leave a receipt in the chat.
  Once the bot's turn has ended, Send replies in the chat with the draft
  attached, asking the bot to send it as it is. Other messages leave the
  draft alone.
- Give a bot the secret it asks for, or decline. It is saved in the
  server's vault. Approve a skill install, connect Telegram, Discord or
  WhatsApp, or sign in to an MCP server or inbox when a bot asks.
- See what a bot waits on above the composer, and stop a wait.
- Rename a bot or change its avatar, file it in a category, mute it,
  turn its routines and triggers on or off, undo or restore its rules, or
  delete it. Create, rename, reorder and delete categories.
- Swipe a bot in the list to mark it read or unread, mute it or delete
  it; or long-press it.
- Chats are marked read on the server, so the desktop's unread dots agree.
- Light and dark mode. Reconnects when the app returns to the foreground.
- Several servers. The More menu lists them, switches between them, and
  adds one. Disconnect removes only the current server and its key.

Not yet: the vault list, computer takeovers, a bot's settings,
push notifications, iPad layout.

## Addresses and the owner key

Like the desktop, the app sends the key only to the one saved origin and
never follows redirects.

- `https://…` works for any host and verifies the certificate.
- `http://` works only for a Tailscale IP (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`),
  and only while this phone has a Tailscale address. With Tailscale off, a
  `100.x` address could reach a carrier's network instead.
- `http://127.0.0.1` also works, which is only useful in the simulator.

Read the key on the server with `cat ~/.else/data/owner-token`.

The key is kept in the iOS Keychain. A build signed without a Keychain
group, such as a simulator package, keeps it in the app's own storage instead.
Device builds get the group from their provisioning profile.

## Build and run

Install NSH 0.11.0 or newer (`curl -fsSL https://nsh.dev/install.sh | sh`, or `nsh update`), the iOS Rust
targets (`rustup target add aarch64-apple-ios-sim aarch64-apple-ios`) and Xcode.
Use rustup's cargo, not Homebrew's: `export PATH=$HOME/.cargo/bin:$PATH`.

```sh
cd apps/mobile
nsh run --target ios                  # simulator; TSX edits reload at once
nsh check                             # type check the TSX
nsh test                              # App.test.tsx and the other *.test.tsx, headless
nsh package --target ios-simulator    # .nsh/out/else.bot.app
nsh run --target macos                # the same app in a macOS window
```

The Rust layer's tests run in `crates/native` (`cargo test`).

For a test server, run `scripts/dev.py api --session mobile` from the
repository root. Point the real provider CLIs at missing paths
(`ELSE_CODEX_BIN=/nonexistent/codex`, and the same for `CLAUDE`, `GROK`,
`CURSOR`, `ANTIGRAVITY`, `OPENCODE`), so only the synthetic provider answers. In the simulator, connect
to the printed `http://127.0.0.1:PORT` with `.else-dev/mobile/data/owner-token`.

## Layout

The client side is shared with the desktop: `crates/client` (`else-client`)
holds the HTTP and WebSocket client, the endpoints, the server origin and
owner key, and the conversation model live events build. `crates/wire`
holds the wire types and the wording both apps show (avatars, schedules).
A fix or a new endpoint there reaches both apps.

`crates/native` (`else-native`) is the NSH apps' client layer, which the
TSX screens import: the saved servers and their keys (Keychain), the
connected server's state as signals, each open chat with its composer and
cards, and the logic and wording of every screen. State and requests stay
in Rust there; see its README.

This app is the TSX on top:

- `App.tsx` mounts the app: the connect form, or the connected server's
  navigation stack, rebuilt for each server session.
- `app/nav.ts` holds the routes; `app/pages/` the screens; `app/components/`
  what they share (the chat's lines and composer, the cards, grouped lists,
  swipe actions).
- `Pages.tsx` opens one page by route for headless tests, whose runner
  cannot press the iOS header buttons that reach them.

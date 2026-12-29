# Install

## Requirements

| Host | Supported |
| --- | --- |
| Linux | Debian 12+, Ubuntu 24.04+, Arch Linux or Omarchy, on AMD64 or ARM64. The app needs GTK 4.14 and WebKitGTK 6.0: Debian 13+, Ubuntu 24.04+, Arch Linux or Omarchy; on Debian 12 install the server alone (`--server-only`) |
| macOS | Apple silicon. Git is required, and Python 3 is needed for the app bundle |

Bot computers on Linux need access to `/dev/kvm`. On macOS they use Apple's Hypervisor framework.

## Run the installer

Run it as your normal user, not root:

```sh
curl -fsSL https://raw.githubusercontent.com/else-bot/else/main/install.sh | bash
```

The installer asks what this machine runs:

- Both the server and the app. Pick this for a single machine.
- Server only, for home hardware or a VPS.
- App only, to connect to a server on another machine.

To skip the prompt, append `-s -- --both`, `-s -- --server-only` or `-s -- --app-only` to `bash`.

The installer picks the newest stable release, downloads its binaries into `~/.else`, and checks their SHA256 checksums and versions. If a release has no binaries yet, it builds that tag from source.

| Flag | Effect |
| --- | --- |
| `--from-source` | Always build locally. Needs Rust and a C toolchain; the installer also fetches the pinned NSH CLI to package the app (on Linux with clang and the GTK 4 and WebKitGTK 6.0 development packages, which it installs) |
| `--version X.Y.Z` | Install a specific release |

The installer asks before it installs missing system packages, and asks whether to start the server at login. Server installs also get Microsandbox and the bot computer image. App-only installs need neither, and need no provider CLI.

On Linux, log out and back in if the installer added you to the `kvm` group.

## Sign in to a provider

Bots run on a provider CLI installed on the server. Install at least one and sign in as the user who runs else.bot:

| Provider | Sign in |
| --- | --- |
| [Codex CLI](https://developers.openai.com/codex/cli) | `codex login` |
| [Claude Code](https://claude.com/product/claude-code) | Run `claude` and finish sign-in |
| Grok Build | `grok login` |
| [Cursor CLI](https://cursor.com/cli) | `cursor-agent login` |
| [Antigravity CLI](https://antigravity.google) | Run `agy` and finish sign-in |
| [OpenCode](https://opencode.ai) | `opencode auth login` |

The installer checks for these CLIs but does not install them. Provider CLIs run as your user and can read your host files. Bot computers are isolated VMs.

Bots on Grok need Grok Build 1.0.88 or newer. Run `grok update` to upgrade an older copy.

### Cursor

Install the Cursor CLI with `curl https://cursor.com/install -fsS | bash`, then run `cursor-agent login`. else.bot needs version 2026.08.11 or newer, and finds it in `~/.local/bin`, where its installer puts it, or on `PATH`. Set `ELSE_CURSOR_BIN` to use another copy.

Each bot runs the CLI with its own home directory, so your Cursor rules, MCP servers, hooks, plugins and Claude Code settings never load into a bot. Only your login is shared. The project's `.cursor/cli.json` and `.envrc` are ignored too. A side effect is that shell commands in your Cursor turns see the bot's home as `~`, not yours.

Turns you start get else.bot's tools plus the shell and file tools. Turns started by an incoming event get only else.bot's tools, and any other tool call fails the turn. Subagents, web search and web fetch are never offered. Turns started by an event run in a private directory, not the bot's project, so hooks, plugins, rules and MCP servers in the project load only in turns you start, which already have the shell. Hooks and plugins your Cursor team manages come with the login and run in every turn. The CLI takes no messages mid-turn, so a message you send while a turn runs is delivered when that turn ends.

### Antigravity

Install Google's Antigravity CLI from [antigravity.google](https://antigravity.google), then run `agy` once and sign in with your Google account. else.bot needs version 1.5.26 or newer and finds `agy` on `PATH`. Set `ELSE_ANTIGRAVITY_BIN` to use another copy, and run `agy update` to upgrade.

The CLI keeps your Google sign-in in the system keyring. On a server without a keyring, run else.bot with `GEMINI_API_KEY` set instead, and bots use the Gemini API with that key. You can also route Antigravity through a CLIProxyAPI gateway in **Settings › Providers**.

Each bot runs the CLI with its own home directory, so your Antigravity settings, rules, skills, plugins, hooks and MCP servers never load into a bot. Every turn starts in a private directory, and the bot reaches its project by path, so hooks, agents, rules and MCP servers in the project's `.agents` folder never load either. Shell commands in your Antigravity turns see the bot's home as `~`, not yours.

Turns you start get else.bot's tools plus the shell and file tools. Turns started by an incoming event get only else.bot's tools. Any other tool call fails the turn, and subagents, the browser, web search and scheduling are never offered. A shell command that formats a disk or deletes a folder outside the project runs only after you approve it on a card, which needs `curl` on the server. The CLI takes no messages mid-turn, so a message you send while a turn runs is delivered when that turn ends.

### OpenCode

Install OpenCode from [opencode.ai](https://opencode.ai), then run `opencode auth login` and sign in to your OpenCode account (Zen or Go). else.bot needs version 2.5.1 or newer and finds `opencode` on `PATH`. Set `ELSE_OPENCODE_BIN` to use another copy, and run `opencode upgrade` to upgrade. Without a sign-in, bots can run only OpenCode's free models.

At each turn, else.bot reads your OpenCode sign-in and gives the bot only its access token, never the refresh token. Your own OpenCode renews the sign-in when you use it. A bot cannot renew it, so it can never sign your OpenCode out. Within about half an hour of the sign-in's end, bots run only free models until you use OpenCode on the server once, which renews it. On a server where nobody uses OpenCode, run else.bot with `OPENCODE_API_KEY` set to an OpenCode API key instead. Provider keys you added inside OpenCode, such as an Anthropic key, are not passed to bots.

Each bot runs OpenCode with its own home directory and its own session store, so your OpenCode settings, agents, plugins, MCP servers, sessions and saved permissions never load into a bot. Your background OpenCode service never sees a bot's sessions either. Every turn starts in a private directory, and the bot reaches its project by path, so `AGENTS.md`, `opencode.json` and plugins in the project never load. Shell commands in your OpenCode turns see the bot's home as `~`, not yours.

Turns you start get else.bot's tools plus the shell and OpenCode's file tools: read, edit, write, patch, glob and grep, and a tool that removes git worktrees of the bot's private directory. Turns started by an incoming event get only else.bot's tools. Any other tool call fails the turn, and subagents, web search, web fetch and skills are never offered. A shell command that formats a disk or deletes a folder outside the project runs only after you approve it on a card. If else.bot cannot be reached, the command does not run. Models list as `provider/model`, such as `opencode-go/glm-5.4`. A reasoning effort other than default runs the model's variant of that name, and a model without that variant fails the turn and names the effort. The CLI takes no messages mid-turn, so a message you send while a turn runs is delivered when that turn ends.

## Open the app

Open else.bot from your app launcher, from `~/Applications/else.bot.app` on macOS, or run:

```sh
elsebot desktop
```

Next, read [Getting started](getting-started.md).

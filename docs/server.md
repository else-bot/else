# Manage the server

## Commands

| Command | Action |
| --- | --- |
| `elsebot update` | Install the newest release |
| `elsebot status` | Show installed and running versions |
| `elsebot start` | Start the server |
| `elsebot stop` | Stop the server and running turns |
| `elsebot restart` | Restart the server |
| `elsebot logs` | Follow server logs |
| `elsebot paths` | Show installation paths |
| `elsebot db` | Open the database for read-only SQL |
| `elsebot migrate --to HOST` | Move this server to another machine |
| `elsebot restore SET_DIR` | Restore a backup set and switch the server to it |
| `elsebot reset` | Erase local data and return to first-run setup |
| `elsebot remove` | Uninstall everything on this machine |

## Update

```sh
elsebot update
```

An update waits for bots to finish their current work. If it reports that the server is busy, run it again later. The installer keeps your settings and data, backs up the database before changing it, and rolls back if the new server fails to start.

You can also update the app and each connected server from **Settings → Updates**.

## Where data lives

| Path | Content |
| --- | --- |
| `~/.else/data` | Conversations, memory, credentials and bot computer state |
| `~/.else/bots` | Bot project files |
| `~/.else/config/.env` | Server settings |
| `~/.else/config/desktop.json` | The app's saved connection |

## Backups

The server makes an encrypted backup every day and keeps the last seven in `~/.else/data/backups`. Change the schedule and retention in **Settings → Backups**.

To make one by hand, stop the server first:

```sh
elsebot stop
elsebot api backup
elsebot start
```

Restoring needs `~/.else/data/secret-key`. Keep a copy of it somewhere safe, apart from the backups, and copy finished backups off the machine.

To restore a set and switch to it:

```sh
elsebot restore ~/.else/data/backups/SET_ID --secret-key /path/to/old/secret-key
```

The set is restored into `~/.else/data-SET_ID`, `config/.env` is pointed at it, and the server restarts. Without `--secret-key`, the restore uses the `secret-key` two levels above the set, then this server's own key. The previous data directory and `config/.env.before-SET_ID` are kept. If the server does not start on the restored data, `config/.env` is put back and the server starts on its previous data.

## Move to another machine

Install else.bot on the new machine first, then run this on the old one:

```sh
elsebot migrate --to user@new-host
```

The old server stops and takes a backup. The set, only the chunks it uses, and the secret key go to the new machine over ssh, which restores them as `elsebot restore` does and starts its server. The old server stays stopped so the bots do not run twice: autostart is turned off and `elsebot start` refuses to run it until you delete `~/.else/config/moved`. This holds even when the connection drops after the new machine has switched, so check the new machine with `elsebot status` before you start the old one again. Remove the old server with `elsebot remove` once the new one works. The new machine needs else.bot in `~/.else`.

When the new machine has another CPU architecture, the restore prints a warning for each bot computer built for the old one. On the new machine, run `elsebot stop`, then `elsebot api upgrade-computer --from-disk <bot-id>` for each bot it names, then `elsebot start`.

Provider logins stay on the old machine. Sign in to each provider on the new one.

Path settings in `config/.env`, such as `SECRET_KEY_FILE`, may start with `~/`.

Bot computers only run on the CPU architecture they were built for. If you restore onto a different one, such as from an arm64 Mac onto an x86_64 server, restore prints a warning for each bot. Point the API at the restored database and directory, keep it stopped, and run `elsebot api upgrade-computer --from-disk <bot-id>` for each bot it names. This rebuilds the computer on the same image for this machine and keeps the bot's files. The old disk is only read, so you can run it again if it fails. Packages the bot installed with APT are installed again. Programs it built or downloaded for the old architecture won't run until it reinstalls them.

## Reset

`elsebot reset` erases this machine's local state so you can start over. Quit the app first. Type `reset` at the prompt, or pass `--yes`.

Reset deletes conversations, memory, credentials, bot projects, computers, backups, logs and desktop preferences. It also removes Claude session transcripts for this installation's bot projects. It stops the server and leaves it stopped. Open the app and choose **Start local** to begin again.

Reset keeps the installed software, the service registration, `config/.env`, your provider CLI logins, remote servers and any backup copies you made elsewhere. It refuses custom storage paths outside `~/.else`.

## Uninstall

`elsebot remove` closes the app, stops the server and bot computers, and deletes the installation, services, launcher entry and all local data. Type `remove` at the prompt, or pass `--yes`.

It keeps shared system packages, provider CLI logins, remote servers and remote backups.

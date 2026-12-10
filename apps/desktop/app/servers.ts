// The saved servers as the window shows them: the rail's entries, the
// quick switcher, the dialogs that edit a server, and opening a server or
// one of its bots. Rust (`Servers` in else-native) owns the servers, their
// monitors and their icons; this keeps only what the window decides.
import { type Accessor, signal, untracked } from "nsh";
import { type ServerEntry, Servers, type SwitcherView } from "else-native";
import { bots, follow, link } from "else-native/session";
import { closeSettings, openSettings, settingsOpen } from "./settings/sheet";
import { select } from "./store";
import { alertProblem, confirm } from "./ui/Dialog";

/** The saved servers in rail order, live. */
export const servers: Accessor<ServerEntry[]> = follow(Servers.list(), []);

/** The quick switcher, live. */
export const switcher: Accessor<SwitcherView> = follow(Servers.switcher(), {
  open: false,
  query: "",
  scope: null,
  rows: [],
  heading: null,
  empty: "",
  selected: 0,
});

/** A dialog about one saved server, at most one at a time. */
export type ServerDialog = { kind: "icon"; server: string };

/** What Settings › Servers shows: the saved servers, or the editor that
 * adds one or edits a saved one. */
export type ServerPage = { kind: "list" } | { kind: "add" } | { kind: "edit"; server: string };

const pageShown = signal<ServerPage>({ kind: "list" });

/** Settings › Servers' page. */
export const serverPage: Accessor<ServerPage> = pageShown;

/** Shows `page` in Settings › Servers, opening the sheet there, as GPUI's
 * rail Add and Edit connection… do. */
export async function openServerPage(page: ServerPage) {
  if (page.kind === "list" || (await openSettings("server", true))) pageShown.set(page);
}

const dialogShown = signal<ServerDialog | null>(null);

/** The server dialog over the window, if any. */
export const serverDialog: Accessor<ServerDialog | null> = dialogShown;

export function openServerDialog(dialog: ServerDialog) {
  dialogShown.set(dialog);
}

export function closeServerDialog() {
  dialogShown.set(null);
}

/** The server in use's entry. */
export function activeServer(): ServerEntry | undefined {
  return servers().find((server) => server.active);
}

// A bot to select once its server shows: the quick switcher or a
// notification opened a bot on another server.
const pendingBot = signal<string | null>(null);

/** Selects the pending bot once its server's list has it; the shell calls
 * this from an effect. */
export function landPendingBot() {
  const bot = pendingBot();
  if (!bot || link().session === 0) return;
  if (!bots().some((item) => item.id === bot)) return;
  untracked(() => {
    pendingBot.set(null);
    select(bot);
  });
}

/** Shows server `id`; its bots show at once from the last check. Another
 * server's panes replace this one's, so an open Settings sheet closes
 * first, asking when its pane holds edits; kept edits keep this server.
 * `bot` is selected once the new server's list has it. */
export async function openServer(id: string, bot: string | null = null) {
  if (untracked(activeServer)?.id !== id && untracked(settingsOpen) && !(await closeSettings())) return;
  pendingBot.set(bot);
  Servers.select(id).catch((error) => {
    // The server did not open: its bot must not be selected later.
    if (untracked(pendingBot) === bot) pendingBot.set(null);
    alertProblem("Couldn't open the server")(error);
  });
}

/** Shows `bot` of server `server`, switching servers first if need be. */
export function openBot(server: string, bot: string) {
  const active = untracked(activeServer);
  if (active?.id === server) {
    select(bot);
    return;
  }
  openServer(server, bot);
}

/** Opens the server with rail number `slot` (1…9), as Primary+1…9 do. */
export function openSlot(slot: number) {
  const entry = untracked(servers).find((server) => server.slot === slot);
  if (entry) {
    Servers.remember(entry.id, null).catch(() => {});
    openServer(entry.id);
  }
}

/** Opens the quick switcher, or closes it when it shows. */
export function toggleSwitcher() {
  if (untracked(switcher).open) Servers.closeSwitcher();
  else Servers.openSwitcher();
}

/** Removes a saved server after the platform's confirmation. */
export async function removeServer(entry: ServerEntry) {
  const go = await confirm(
    `Remove ${entry.name}?`,
    entry.active
      ? "This desktop forgets its address and owner key and opens the next saved server. The server and its bots keep running."
      : "This desktop forgets its address and owner key. The server and its bots keep running.",
    "Remove",
  );
  if (!go) return;
  await Servers.remove(entry.id).catch(alertProblem("Couldn't remove the server"));
}

/** Moves a saved server one place up (−1) or down (1). */
export function shiftServer(id: string, by: number) {
  Servers.shift(id, by).catch(alertProblem("Couldn't move the server"));
}

/** Says the window's text in a server's health ("Online · 3 unread"). */
export function detail(entry: ServerEntry): string {
  return [entry.status, entry.unreadLine, entry.waitingLine].filter(Boolean).join(" · ");
}

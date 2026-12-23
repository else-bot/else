// The window's own state: the bot selected in the sidebar, which panes and
// dialogs show, where the keyboard focus goes, and the commands the menu
// bar, the shortcuts and the buttons share. The server's state is Rust's
// (`else-native`); this keeps only what the desktop's layout decides.
import { type Accessor, type InputRef, signal, untracked, type ViewRef } from "nsh";
import { Chats, Details, Session } from "else-native";
import { botList, bots } from "else-native/session";
import { alertProblem, confirm } from "./ui/Dialog";

/** A dialog over the window, at most one at a time. */
export type DialogRoute =
  | { kind: "new-bot" }
  | { kind: "edit-bot"; bot: string }
  | { kind: "category"; category: string | null }
  | { kind: "move"; bot: string }
  | { kind: "rules"; bot: string; tab: RulesTab; version: number | null };

/** The rules dialog's tabs. */
export type RulesTab = "rules" | "history";

const selectedBot = signal<string | null>(null);
const detailsOpen = signal(false);
const findOpen = signal(false);
const dialogShown = signal<DialogRoute | null>(null);

/** The bot whose conversation shows; none before the list has one. */
export const selected: Accessor<string | null> = selectedBot;

/** The details panel shows on the right. */
export const details: Accessor<boolean> = detailsOpen;

/** The find bar shows over the conversation. */
export const finding: Accessor<boolean> = findOpen;

/** The dialog over the window, if any. */
export const dialog: Accessor<DialogRoute | null> = dialogShown;

/** The bots in the sidebar's order, each once (a waiting bot also shows in
 * its category). */
export function order(): string[] {
  const seen = new Set<string>();
  const ids: string[] = [];
  for (const line of botList().lines) {
    const id = line.bot?.id;
    if (id && !seen.has(id)) {
      seen.add(id);
      ids.push(id);
    }
  }
  return ids;
}

/** Shows `bot`'s conversation. */
export function select(bot: string | null) {
  if (untracked(selectedBot) === bot) return;
  findOpen.set(false);
  selectedBot.set(bot);
}

/** Moves the selection `by` rows in the sidebar's order, stopping at its ends. */
export function moveSelection(by: number) {
  const ids = untracked(order);
  if (ids.length === 0) return;
  const at = ids.indexOf(untracked(selectedBot) ?? "");
  const next = at < 0 ? (by > 0 ? 0 : ids.length - 1) : Math.min(Math.max(at + by, 0), ids.length - 1);
  select(ids[next]);
}

/** Keeps the selection on a bot of the list: `preferred` (the one last
 * opened) or the first one once it loads, none once the selected bot is
 * gone. */
export function keepSelection(preferred: string | null = null) {
  const list = botList();
  if (!list.loaded || list.searching) return;
  const current = untracked(selectedBot);
  const known = (id: string | null) => id !== null && bots().some((bot) => bot.id === id);
  if (known(current)) return;
  untracked(() => select(known(preferred) ? preferred : (order()[0] ?? null)));
}

/** Forgets the selection and the panes: another server opened. */
export function resetWindow() {
  selectedBot.set(null);
  findOpen.set(false);
  dialogShown.set(null);
}

export function openDialog(route: DialogRoute) {
  dialogShown.set(route);
}

export function closeDialog() {
  dialogShown.set(null);
}

export function toggleDetails() {
  if (untracked(selectedBot)) detailsOpen.update((open) => !open);
}

export function setDetails(open: boolean) {
  detailsOpen.set(open);
}

export function toggleFind() {
  if (untracked(selectedBot)) findOpen.update((open) => !open);
}

export function closeFind() {
  findOpen.set(false);
}

// The keyboard focus: the sidebar's list and the composer register their
// views; Enter in the sidebar focuses the composer and Escape there goes
// back.
let sidebarView: ViewRef | undefined;
let composerInput: InputRef | undefined;

export function registerSidebar(view: ViewRef) {
  sidebarView = view;
}

/** A click on a bot's row asked for its composer, which may not be there yet. */
let focusWhenOpen = false;

export function registerComposer(input: InputRef | undefined) {
  composerInput = input;
  if (input && focusWhenOpen) {
    focusWhenOpen = false;
    input.focus();
  }
}

/** Opens `bot` with its composer focused, as a click on its row does in
 * the GPUI sidebar. */
export function openBot(bot: string) {
  if (untracked(selectedBot) === bot) return focusComposer();
  focusWhenOpen = true;
  select(bot);
}

export function focusComposer() {
  composerInput?.focus();
}

/** Focuses the composer with the caret at `caret`. */
export function focusComposerAt(caret: number) {
  composerInput?.focus();
  composerInput?.setSelection(caret);
}

export function focusSidebar() {
  sidebarView?.focus();
}

// The commands. Each takes the selected bot; with none it does nothing,
// and the menu shows it disabled.

export function newBot() {
  openDialog({ kind: "new-bot" });
}

export function newCategory() {
  openDialog({ kind: "category", category: null });
}

/** Opens Move to Category for `bot`; the main bot stays pinned at the top,
 * as in the GPUI app, so it has none. */
export function moveToCategory(bot = untracked(selectedBot)) {
  if (bot && movable(bot)) openDialog({ kind: "move", bot });
}

/** `bot` can move to a category: any bot but the pinned main one. */
export function movable(bot: string | null): boolean {
  const item = bots().find((b) => b.id === bot);
  return !!item && !item.main;
}

/** Opens `bot`'s rules: the Rules tab, or History on `version` (the
 * newest when none). */
export function openRules(bot: string, tab: RulesTab = "rules", version: number | null = null) {
  openDialog({ kind: "rules", bot, tab, version });
}

export function editBot(bot = untracked(selectedBot)) {
  if (bot) openDialog({ kind: "edit-bot", bot });
}

export function stopWork(bot = untracked(selectedBot)) {
  if (bot) Chats.stop(bot).catch(alertProblem("Couldn't stop the work"));
}

export function loadOlder(bot = untracked(selectedBot)) {
  if (bot) Chats.loadOlder(bot).catch(() => {});
}

/** Whether `bot` may be deleted: not the server's main bot. */
export function deletable(bot: string | null): boolean {
  const item = bots().find((b) => b.id === bot);
  return !!item && !item.main;
}

/** Deletes `bot` after the platform's confirmation. */
export async function deleteBot(bot = untracked(selectedBot)) {
  const item = untracked(bots).find((b) => b.id === bot);
  if (!item || item.main) return;
  const go = await confirm(`Delete ${item.name}?`, await Details.deleteConfirmation("bot", 0), "Delete");
  if (!go) return;
  await Session.deleteBot(item.id).catch(alertProblem("Couldn't delete the bot"));
}

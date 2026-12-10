// Whether the Settings sheet shows, which section, and whether the pane
// shown holds edits that leaving would discard. Opened by Primary+, and
// else.bot ▸ Settings…; switching sections or closing asks first when it
// does.
import { type Accessor, signal, untracked } from "nsh";
import { confirm } from "../ui/Dialog";
import type { SectionId } from "./sections";

const shown = signal(false);
const current = signal<SectionId>("server");
const dirty = signal(false);
// The bot an Email pane opened from a chat hands a new inbox to.
const emailBot = signal<string | null>(null);
// The bot a Usage pane opened from its details shows first.
const usageBot = signal<string | null>(null);

/** The sheet shows. */
export const settingsOpen: Accessor<boolean> = shown;

/** The section it shows. */
export const settingsSection: Accessor<SectionId> = current;

/** The bot the Email pane was opened for, if any. */
export const settingsEmailBot: Accessor<string | null> = emailBot;

/** The pane shown says whether it holds unsaved edits. */
export function setDirty(now: boolean) {
  dirty.set(now);
}

/** Whether leaving the pane may go ahead: asks when it holds edits. */
async function mayLeave(): Promise<boolean> {
  if (!untracked(dirty)) return true;
  const go = await confirm(
    "Discard your changes?",
    "What you typed on this page has not been saved.",
    "Discard",
  );
  if (go) dirty.set(false);
  return go;
}

/** Opens the sheet at `section`, or where it was; whether it did. Leaving
 * the pane shown, or replacing its page (`replacing`), asks first when it
 * holds edits. */
export async function openSettings(section?: SectionId, replacing = false): Promise<boolean> {
  const leaving = untracked(shown) && section !== undefined && (replacing || section !== untracked(current));
  if (leaving && !(await mayLeave())) return false;
  if (section) current.set(section);
  if (section !== "email") emailBot.set(null);
  usageBot.set(null);
  shown.set(true);
  return true;
}

/** Opens the Email pane with its add form, the new inbox handed to `bot`. */
export async function openEmailFor(bot: string) {
  if (untracked(shown) && !(await mayLeave())) return;
  emailBot.set(bot);
  current.set("email");
  shown.set(true);
}

/** The bot the Usage pane was opened for, if any. */
export const settingsUsageBot: Accessor<string | null> = usageBot;

/** Opens the Usage pane on `bot`, as its details' Usage › Open does. */
export async function openUsageFor(bot: string) {
  if (untracked(shown) && untracked(current) !== "usage" && !(await mayLeave())) return;
  usageBot.set(bot);
  current.set("usage");
  emailBot.set(null);
  shown.set(true);
}

/** Shows `section`, once the pane shown may be left. */
export async function selectSection(section: SectionId) {
  if (section === untracked(current)) return;
  if (!(await mayLeave())) return;
  emailBot.set(null);
  usageBot.set(null);
  current.set(section);
}

/** Closes the sheet, once the pane shown may be left; `force` does not ask.
 * Whether it closed (false when the owner kept their edits). */
export async function closeSettings(force = false): Promise<boolean> {
  if (!force && !(await mayLeave())) return false;
  dirty.set(false);
  emailBot.set(null);
  usageBot.set(null);
  shown.set(false);
  return true;
}

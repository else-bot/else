// "View" on a rule change in the transcript: the details panel opens on
// that version of the bot's rules, where Undo restores the one before.
import { signal } from "nsh";
import { setDetails } from "../store";

const asked = signal<{ bot: string; version: number; at: number } | null>(null);

/** The rules version the owner asked to see, stamped so asking twice opens twice. */
export const ruleRequest = asked;

export function viewRuleChange(bot: string, version: number) {
  setDetails(true);
  asked.set({ bot, version, at: Date.now() });
}

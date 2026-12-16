// "View" on a rule change in the transcript: the rules dialog opens on
// History at that version, where the footer's action restores the one
// before.
import { openRules } from "../store";

export function viewRuleChange(bot: string, version: number) {
  openRules(bot, "history", version);
}

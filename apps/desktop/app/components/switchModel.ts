// "Switch model" beside a turn whose model cannot run now: the details
// panel opens on the bot's Model view.
import { signal } from "nsh";
import { setDetails } from "../store";

const asked = signal<{ bot: string; at: number } | null>(null);

/** The bot whose model the owner asked to switch, stamped so asking twice opens twice. */
export const modelRequest = asked;

export function switchModel(bot: string) {
  setDetails(true);
  asked.set({ bot, at: Date.now() });
}

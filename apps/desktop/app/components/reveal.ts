// Showing one message of the transcript: Find asks for it (after Rust has
// loaded the messages around it, `Chats.reveal`), the transcript scrolls
// it near the middle and flashes it for a moment.
import { signal } from "nsh";

/** The message to bring into view, with a stamp so asking twice scrolls twice. */
const asked = signal<{ bot: string; item: string; at: number } | null>(null);
const flashing = signal<{ item: string; at: number } | null>(null);
let flashTimer: ReturnType<typeof setTimeout> | undefined;

export const revealRequest = asked;

/** The message flashing now, by id. */
export const flashed = () => flashing()?.item ?? null;

/** The latest flash, stamped, so a message brought in twice hears both. */
export const lastFlash = flashing;

/** Brings message `item` of `bot`'s transcript into view and flashes it. */
export function revealMessage(bot: string, item: string) {
  asked.set({ bot, item, at: Date.now() });
}

/** The transcript scrolled to `item`: it flashes for a moment. */
export function flash(item: string) {
  flashing.set({ item, at: Date.now() });
  if (flashTimer) clearTimeout(flashTimer);
  flashTimer = setTimeout(() => flashing.set(null), 1200);
}

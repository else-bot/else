// Chats kept open after switching away, and the one the pointer rests on,
// so showing that bot draws it at once (`Chats.keepWarm`).
import { Chats } from "else-native";

/** How long the pointer rests on a bot before its chat preloads. */
const DWELL_MS = 200;
let resting: ReturnType<typeof setTimeout> | undefined;

/** Keeps `bot`'s chat warm now. */
export function keepWarm(bot: string) {
  Chats.keepWarm(bot).catch(() => {});
}

/** The pointer came onto `bot`'s row: its chat preloads if it stays. */
export function pointerOn(bot: string) {
  if (resting) clearTimeout(resting);
  resting = setTimeout(() => keepWarm(bot), DWELL_MS);
}

/** The pointer left a row. */
export function pointerOff() {
  if (resting) clearTimeout(resting);
  resting = undefined;
}

// The window's side of a bot's computer: which tab the details panel
// shows, and a take-over on its way to the Computer tab's screen. Taking
// over opens the panel on the Computer tab, records that the owner took the
// bot's request (the bot keeps waiting until they hand it back), and the
// tab takes control once its screen is open. The screen and the request
// are Rust's (`Computer`).
import { type Accessor, signal } from "nsh";
import { Chats, Computer, type Handoff } from "else-native";
import { useScope } from "else-native/scope";
import { setDetails } from "./store";
import { alertProblem } from "./ui/Dialog";

export type DetailsTab = "details" | "computer";

const tab = signal<DetailsTab>("details");
const pendingTakeOver = signal<string | null>(null);
const screenControlled = signal(false);

/** The owner controls a bot's computer from its focused screen: the keys
 * go to that computer. The app's own shortcuts are mounted only while this
 * is false, since the keymap runs before the screen's key capture. */
export const controlling: Accessor<boolean> = screenControlled;

/** Set by the computer's screen as control or its focus changes. */
export function setControlling(on: boolean) {
  screenControlled.set(on);
}

/** The details panel's tab. */
export const detailsTab: Accessor<DetailsTab> = tab;

export function showDetailsTab(next: DetailsTab) {
  tab.set(next);
}

/** The bot whose Computer tab takes control once its screen is open. */
export const takeOverPending: Accessor<string | null> = pendingTakeOver;

/** Clears the pending take-over once the tab started it. */
export function tookOver() {
  pendingTakeOver.set(null);
}

/** Opens `bot`'s screen in control; the first time, records that the owner
 * took over its request `handoff`. */
export function takeOver(bot: string, handoff: Handoff | null) {
  tab.set("computer");
  setDetails(true);
  pendingTakeOver.set(bot);
  if (handoff && !handoff.taken) {
    Computer.settle(bot, handoff.id, "take").catch(alertProblem("Couldn't take over the computer"));
  }
}

/** Gives the computer back to the bot, whose waiting turn goes on. */
export function handBack(bot: string, handoff: Handoff) {
  Computer.collapse(bot).catch(() => {});
  Computer.settle(bot, handoff.id, "handBack").catch(alertProblem("Couldn't hand the computer back"));
}

/** Declines the bot's request. */
export function decline(bot: string, handoff: Handoff) {
  Computer.settle(bot, handoff.id, "dismiss").catch(alertProblem("Couldn't decline the request"));
}

/** `bot`'s open take-over request, live while the calling view lives. */
export function useHandoff(bot: string): Accessor<Handoff | null> {
  const scope = useScope(
    () => Chats.open(bot),
    (lease) => Computer.handoff(lease),
    (lease) => Chats.close(lease),
    null as Handoff | null,
  );
  return () => scope.state() ?? null;
}

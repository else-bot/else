// The server on this computer: what the launch found (`Local.discover`, once
// per process, from its environment and the installation), the welcome
// card's attempt to connect to it or start it, and saving it once it
// answers. The attempt and its phases are Rust's (`else-native-desktop`).
import { type Accessor, signal, untracked } from "nsh";
import { type LaunchInfo, Local, type LocalCard } from "else-native-desktop";
import { Servers, Session } from "else-native";
import { follow } from "else-native/session";
import { message } from "else-native/scope";

/** What this process found on the machine at launch. */
export const launch: LaunchInfo = Local.discover();

// The installation's own server shows a laptop in the rail; any other,
// a development server on this computer too, its initials (as in GPUI).
Servers.setThisComputer(launch.local?.managed ? launch.local.address : null);

// Not awaited at module level like the app's other state: the tests stand
// in for the machine, and a stand-in cannot give an accessor.
const card = follow<LocalCard>(Local.card(), { phase: null, problem: null, key: "missing", keyProblem: null });

/** The local card, live. */
export const localCard: Accessor<LocalCard> = card;

const saveProblem = signal<string | null>(null);

/** Why the local server answered but could not be saved. */
export const localSaveProblem: Accessor<string | null> = saveProblem;

/** Connects to the local server, starting an installed one, then saves it
 * and opens it. What goes wrong shows on the card. */
export async function startLocal() {
  if (untracked(card).phase) return;
  saveProblem.set(null);
  try {
    const profile = await Local.start();
    if (!profile) return;
    await Session.useServer(profile.address, profile.key);
  } catch (error) {
    // The attempt's own failures are on the card already.
    if (!untracked(card).problem) saveProblem.set(message(error));
  }
}

let resumed = false;

/** Starts the saved local server once per launch: opening the app reopens
 * it, but going back to the connect screen later (after removing the
 * server) waits for the owner. */
export function resumeLocal() {
  if (resumed) return;
  resumed = true;
  startLocal();
}

/** Abandons the attempt running: the owner went to the remote form. */
export function abandonLocal() {
  saveProblem.set(null);
  Local.abandon();
}

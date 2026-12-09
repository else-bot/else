// What the owner typed and has not sent, per server and bot, kept while
// the app runs: switching bots or servers rebuilds the composer, and its
// words come back with it.
import { signal, untracked, type Signal } from "nsh";
import { link } from "else-native/session";

// One signal per server and bot, owned by no composer: a write lands even
// after the composer that started it went (a send resolving after a switch
// clears the draft), and a composer built again meanwhile shows it.
const drafts = new Map<string, Signal<string>>();

/** The composer's text for `bot` of the server in use, kept across
 * rebuilds of the composer. */
export function keptDraft(bot: string): Signal<string> {
  const key = `${untracked(link).origin ?? ""} ${bot}`;
  let draft = drafts.get(key);
  if (!draft) {
    draft = signal("");
    drafts.set(key, draft);
  }
  return draft;
}

// What the owner typed and has not sent, per server and bot, kept while
// the app runs: switching bots or servers rebuilds the composer, and its
// words come back with it.
import { effect, signal, untracked, type Signal } from "nsh";
import { link } from "else-native/session";

const drafts = new Map<string, string>();

/** The composer's text for `bot` of the server in use, kept across
 * rebuilds of the composer. */
export function keptDraft(bot: string): Signal<string> {
  const key = `${untracked(link).origin ?? ""} ${bot}`;
  const draft = signal(drafts.get(key) ?? "");
  effect(() => {
    const text = draft();
    if (text === "") drafts.delete(key);
    else drafts.set(key, text);
  });
  return draft;
}

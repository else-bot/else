// A bot's details, opened for as long as the view that reads them lives:
// the Details panel's panes, its routine view and the rules dialog.
import type { Accessor } from "nsh";
import { Details } from "else-native";
import { type Scope, useScope } from "else-native/scope";

/** Opens `bot`'s details while the calling view lives, and reads what
 * `read` takes from them by its lease. */
export function useBot<S>(bot: string, read: (lease: number) => Promise<Accessor<S>>, empty: S): Scope<number, S> {
  return useScope(() => Details.open(bot), read, (lease) => Details.close(lease), empty);
}

// Where Settings › Servers' editor starts: on this machine's server or a
// remote one, as GPUI's editor chose.

/** Where a server's bots run. */
export type Location = "local" | "remote";

/** The editor's first location: adding starts on this machine's server
 * when there is one, and editing starts where the saved server is (this
 * machine's when its address is the installation's). `localAddress` and
 * `editedHost` are host and port (`127.0.0.1:7878`); `editedHost` is null
 * when adding. */
export function initialLocation(localAddress: string | null, editedHost: string | null): Location {
  if (localAddress === null) return "remote";
  if (editedHost === null) return "local";
  return editedHost === localAddress ? "local" : "remote";
}

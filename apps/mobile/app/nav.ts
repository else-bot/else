// The connected server's navigation stack, made again for each server so
// a switch starts from its bot list.
import { createNavStack, type NavStackState } from "nsh/base";

export type Route =
  | { name: "bots" }
  | { name: "chat"; bot: string; title: string }
  | { name: "details"; bot: string }
  | { name: "model"; bot: string }
  | { name: "rules"; bot: string }
  | { name: "rules-version"; bot: string; version: number }
  | { name: "routine"; bot: string; routine: string }
  | { name: "category-picker"; bot: string }
  | { name: "edit-bot"; bot: string }
  | { name: "search"; bot: string }
  | { name: "mail"; mail: string; subject: string }
  | { name: "add-server" };

let current: NavStackState<Route> | null = null;

/** A fresh stack at the bot list, for the server just opened. */
export function newStack(): NavStackState<Route> {
  current = createNavStack<Route>([{ name: "bots" }]);
  return current;
}

/** The stack on screen; pages that push call it. */
export function nav(): NavStackState<Route> {
  if (!current) throw new Error("No server is open.");
  return current;
}

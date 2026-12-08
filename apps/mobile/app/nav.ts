// The connected server's navigation stack, made again for each server so
// a switch starts from its bot list, and the form sheet presented over it.
import { type Accessor, signal } from "nsh";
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
  | { name: "match"; bot: string; item: string; seq: number }
  | { name: "mail"; mail: string; subject: string }
  | { name: "skill-files"; bot: string; key: string; title: string }
  | { name: "skill-file"; path: string; body: string }
  | { name: "add-server" }
  | { name: "new-bot" }
  | { name: "edit-bot"; bot: string }
  | { name: "categories" }
  | { name: "category"; category: string | null }
  | { name: "category-picker"; bot: string };

/** The routes presented as a page sheet over the stack, as Contacts and
 * Calendar present New and Edit, rather than pushed onto it. */
export type SheetRoute = Extract<Route, { name: "new-bot" } | { name: "edit-bot" }>;

function isSheet(route: Route): route is SheetRoute {
  return route.name === "new-bot" || route.name === "edit-bot";
}

let current: NavStackState<Route> | null = null;
let presenting: NavStackState<Route> | null = null;
const shown = signal<SheetRoute | null>(null);

/** The sheet shown over the stack, if any. */
export const sheet: Accessor<SheetRoute | null> = shown;

/** Closes the sheet: its changes are saved, or were discarded. */
export function closeSheet() {
  shown.set(null);
}

/** A fresh stack at the bot list, for the server just opened. */
export function newStack(): NavStackState<Route> {
  current = createNavStack<Route>([{ name: "bots" }]);
  shown.set(null);
  const stack = current;
  // A sheet's route presents the sheet, unless one is shown already.
  presenting = {
    routes: stack.routes,
    push: (route) => {
      if (!isSheet(route)) stack.push(route);
      else if (!shown()) shown.set(route);
    },
    pop: (count) => stack.pop(count),
    popToRoot: () => stack.popToRoot(),
    replace: (route) => stack.replace(route),
    setRoutes: (routes) => stack.setRoutes(routes),
    remove: (route) => stack.remove(route),
  };
  return current;
}

/** The stack on screen; pages that push call it. */
export function nav(): NavStackState<Route> {
  if (!presenting) throw new Error("No server is open.");
  return presenting;
}

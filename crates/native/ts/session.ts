// The connected server's state and the connect form's logic, for both
// apps' TSX screens. The state lives in Rust (`src/session.rs`); these are
// its accessors and the calls that change it.
import { type Accessor, cleanup, computed, signal } from "nsh";
import { type BotItem, type BotList, type LinkState, Session } from "else-native";

/** Rust state that arrives as a Promise of an accessor (dev builds have
 * no top-level await): its value once it has come, `empty` until then, and
 * what `failed` makes of why it did not come. */
export function follow<T>(
  accessor: Promise<Accessor<T>>,
  empty: T,
  failed: (problem: string) => T = () => empty,
): Accessor<T> {
  const reader = signal<Accessor<T> | null>(null);
  const problem = signal<string | null>(null);
  accessor
    .then((read) => reader.set(read))
    .catch((error) => problem.set(error instanceof Error ? error.message : String(error)));
  return computed(() => {
    const why = problem();
    if (why !== null) return failed(why);
    return reader()?.() ?? empty;
  });
}

// Each accessor below follows Rust's once it has come (`ready`).
function mirror<T>(initial: T, accessor: Promise<Accessor<T>>): [Accessor<T>, Promise<void>] {
  return [follow(accessor, initial), accessor.then(() => {})];
}

const [linkValue, linkReady] = mirror<LinkState>(
  { origin: null, host: null, session: 0, live: "connecting", problem: null },
  Session.link(),
);
const [botsValue, botsReady] = mirror<BotItem[]>([], Session.bots());
const [botListValue, botListReady] = mirror<BotList>(
  { loaded: false, query: "", searching: false, lines: [] },
  Session.botList(),
);

/** The server in use and its live connection, live. */
export const link: Accessor<LinkState> = linkValue;

/** The connected server's bots, in its order, live. */
export const bots: Accessor<BotItem[]> = botsValue;

/** The bot list in sections, or narrowed by its search (`Session.search`), live. */
export const botList: Accessor<BotList> = botListValue;

/** Resolves once the accessors above follow Rust's state. */
export const ready: Promise<void> = Promise.all([linkReady, botsReady, botListReady]).then(() => {});

/** Where a connect form is. */
export type ConnectStep =
  | { kind: "editing" }
  | { kind: "checking" }
  | { kind: "failed"; message: string };

/**
 * A form that adds a server: its address and owner key, checked against the
 * server before they are saved. Once it is saved, `link().origin` is that
 * server and the app shows it. A form closed during the check saves
 * nothing.
 */
export function connectForm() {
  let open = true;
  cleanup(() => {
    open = false;
  });
  const address = signal("");
  const key = signal("");
  const step = signal<ConnectStep>({ kind: "editing" });
  const checking = computed(() => step().kind === "checking");
  const ready = computed(
    () => address().trim() !== "" && key().trim() !== "" && !checking(),
  );
  const problem = computed(() => {
    const now = step();
    return now.kind === "failed" ? now.message : null;
  });

  async function submit() {
    if (!ready()) return;
    // What was checked is what is saved, whatever is typed meanwhile.
    const [checkedAddress, checkedKey] = [address(), key()];
    step.set({ kind: "checking" });
    try {
      await Session.checkServer(checkedAddress, checkedKey);
      if (!open) return;
      await Session.useServer(checkedAddress, checkedKey);
      step.set({ kind: "editing" });
    } catch (error) {
      if (!open) return;
      const message = error instanceof Error ? error.message : String(error);
      step.set({ kind: "failed", message });
    }
  }

  return { address, key, checking, ready, problem, submit };
}

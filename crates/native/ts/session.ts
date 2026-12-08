// The connected server's state and the connect form's logic, for both
// apps' TSX screens. The state lives in Rust (`src/session.rs`); these are
// its accessors and the calls that change it.
import { type Accessor, cleanup, computed, signal } from "nsh";
import { type BotItem, type LinkState, Session } from "else-native";

/** The server in use and its live connection, live. */
export const link: Accessor<LinkState> = await Session.link();

/** The connected server's bots, in its order, live. */
export const bots: Accessor<BotItem[]> = await Session.bots();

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

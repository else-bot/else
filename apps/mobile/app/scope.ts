// What a page keeps open in Rust while it shows (`else-native`'s forms, a
// bot's details, a chat's search): opened with the page, closed when it
// goes, once the open has resolved. Its handle and its state arrive as
// Promises; until then the page shows `empty`.
import { type Accessor, cleanup, computed, signal } from "nsh";

export interface Scope<H, S> {
  /** What its calls take (a form's id, a bot's id), once Rust opened it. */
  handle: Accessor<H | null>;
  /** Its state, live; `empty` until it has come. */
  state: Accessor<S>;
  /** The state has come. */
  loaded: Accessor<boolean>;
  /** Why it could not open or be read. */
  failed: Accessor<string | null>;
  /** Runs `act` with the handle once it is open; nothing before. */
  act: (act: (handle: H) => unknown) => void;
}

/** Opens a scope with the calling page and closes it when the page goes:
 * `open` resolves to its handle, `read` to its state, `close` ends it. A
 * page that goes before the open resolves closes it once it does. */
export function useScope<H, S>(
  open: () => Promise<H>,
  read: (handle: H) => Promise<Accessor<S>>,
  close: (handle: H) => unknown,
  empty: S,
): Scope<H, S> {
  let gone = false;
  const handle = signal<H | null>(null);
  const reader = signal<Accessor<S> | null>(null);
  const failed = signal<string | null>(null);
  open()
    .then((opened) => {
      // The page went before Rust answered: close what it opened.
      if (gone) {
        close(opened);
        return;
      }
      handle.set(opened);
      return read(opened).then((accessor) => reader.set(accessor));
    })
    .catch((error) => failed.set(message(error)));
  cleanup(() => {
    gone = true;
    const opened = handle();
    if (opened !== null) close(opened);
  });
  return {
    handle,
    state: computed(() => reader()?.() ?? empty),
    loaded: computed(() => reader() !== null),
    failed,
    act: (act) => {
      const opened = handle();
      if (opened !== null) act(opened);
    },
  };
}

/** A form (`else-native`'s `BotForms`, `Categories`, `BotModel`): a scope
 * whose handle is the form's id. */
export type Form<S> = Scope<number, S>;

/** The message of a rejected call. */
export function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

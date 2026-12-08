// A form a page keeps in Rust while it shows (`else-native`'s `BotForms`
// and `Categories`): opened with the page, closed when it goes. Its id and
// its state arrive as Promises; until then the page shows `empty`.
import { type Accessor, cleanup, computed, signal } from "nsh";

export interface Form<S> {
  /** The form's id, once Rust has opened it. */
  id: Accessor<number | null>;
  /** Its state, live; `empty` until it has come. */
  state: Accessor<S>;
  /** The state has come. */
  loaded: Accessor<boolean>;
  /** Why it could not open. */
  failed: Accessor<string | null>;
  /** Runs `act` with the form's id once it is open; nothing before. */
  act: (act: (id: number) => unknown) => void;
}

export function useForm<S>(
  open: () => Promise<number>,
  read: (id: number) => Promise<Accessor<S>>,
  close: (id: number) => unknown,
  empty: S,
): Form<S> {
  let gone = false;
  const id = signal<number | null>(null);
  const reader = signal<Accessor<S> | null>(null);
  const failed = signal<string | null>(null);
  open()
    .then((form) => {
      // The page went before Rust answered: close what it opened.
      if (gone) {
        close(form);
        return;
      }
      id.set(form);
      return read(form).then((accessor) => reader.set(accessor));
    })
    .catch((error) => failed.set(error instanceof Error ? error.message : String(error)));
  cleanup(() => {
    gone = true;
    const form = id();
    if (form !== null) close(form);
  });
  return {
    id,
    state: computed(() => reader()?.() ?? empty),
    loaded: computed(() => reader() !== null),
    failed,
    act: (act) => {
      const form = id();
      if (form !== null) act(form);
    },
  };
}

/** The message of a rejected call. */
export function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

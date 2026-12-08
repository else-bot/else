// Rust state that arrives as a Promise of an accessor, followed from then.
import { type Accessor, computed, signal } from "nsh";

/** `accessor`'s value once it has come, `empty` until then; `failed` with
 * why it did not come. */
export function follow<T>(accessor: Promise<Accessor<T>>, empty: T, failed: (problem: string) => T): Accessor<T> {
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

/** What went wrong, as a message. */
export function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

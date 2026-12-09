// Holding the primary modifier (⌘ on macOS, Ctrl elsewhere) alone for
// 300 ms shows each rail server's Primary+1…9 hint, as the GPUI app does;
// releasing it, adding another modifier or pressing a key that is not a
// server's digit hides them until the modifier is held again. The window
// tells the root view each key transition (`onKeyDown` / `onKeyUp`, which
// bubble there from the focused view); it invents no release on blur, so
// losing the focus hides them too.
import { platform, signal, type KeyEvent } from "nsh";

const HOLD_MS = 300;
const mac = platform.os === "macos";

type Hold =
  | { kind: "idle" }
  | { kind: "arming"; since: number }
  | { kind: "shown" }
  // Another modifier or key joined: no hints until every modifier is up.
  | { kind: "spoiled" };

const hold = signal<Hold>({ kind: "idle" });

/** The hints show now. */
export const hintsShown = () => hold().kind === "shown";

type Mods = KeyEvent["modifiers"];

const primaryOnly = (m: Mods) =>
  (mac ? m.platform && !m.control : m.control && !m.platform) && !m.alt && !m.shift;
const any = (m: Mods) => m.platform || m.control || m.alt || m.shift;
const digit = (key: string) => key.length === 1 && key >= "1" && key <= "9";

function modifiersNow(m: Mods) {
  const now = hold();
  if (!any(m)) return hold.set({ kind: "idle" });
  if (!primaryOnly(m)) return hold.set({ kind: "spoiled" });
  if (now.kind !== "idle") return;
  const since = Date.now();
  hold.set({ kind: "arming", since });
  setTimeout(() => {
    const later = hold();
    if (later.kind === "arming" && later.since === since) hold.set({ kind: "shown" });
  }, HOLD_MS);
}

const MODIFIER_KEYS = new Set(["Meta", "Control", "Alt", "Shift", "OS", "Super"]);

/** For the window's root view. */
export function onKeyDown(e: KeyEvent) {
  if (MODIFIER_KEYS.has(e.key)) return modifiersNow(e.modifiers);
  const now = hold();
  // A server's digit keeps the hints up; any other key spoils them.
  if (now.kind === "shown" && digit(e.key) && primaryOnly(e.modifiers)) return;
  if (now.kind === "arming" || now.kind === "shown") hold.set({ kind: "spoiled" });
}

/** For the window's root view. */
export function onKeyUp(e: KeyEvent) {
  if (MODIFIER_KEYS.has(e.key)) modifiersNow(e.modifiers);
}

/** The window lost the focus: it hears no release, so the hold ends. */
export function blurred() {
  hold.set({ kind: "idle" });
}

/** What a hint says for slot `n` (1…9): "⌘1", "Ctrl+1". */
export function hint(n: number): string {
  return mac ? `⌘${n}` : `Ctrl+${n}`;
}

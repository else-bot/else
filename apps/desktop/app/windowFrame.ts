// The main window's frame on macOS, kept where the GPUI app keeps it
// (`desktop.window.json` beside the desktop profile, per display), so an
// upgrade opens the window where the old app left it. Rust converts between
// that file's display UUIDs and the displays NSH reports.
import { untracked } from "nsh";
import { displays, isAvailable, Window, type WindowProps } from "nsh/desktop";
import { type FrameDisplay, WindowFrame } from "else-native-desktop";

const SAVE_DELAY = 500;

function areas(): FrameDisplay[] {
  return untracked(displays).map((display) => ({
    id: display.id,
    x: display.bounds.origin.x,
    y: display.bounds.origin.y,
    width: display.bounds.size.width,
    height: display.bounds.size.height,
  }));
}

/** Where the main window opens, from the saved frame (none off macOS or
 * when its display is gone: the window opens at its default place). */
export function restoredFrame(): Pick<WindowProps, "defaultSize" | "defaultPosition" | "defaultMode"> {
  if (!isAvailable) return {};
  const placed = WindowFrame.restore(areas());
  if (!placed) return {};
  return {
    defaultSize: { width: placed.width, height: placed.height },
    defaultPosition: { x: placed.x, y: placed.y },
    defaultMode: placed.fullScreen ? "fullScreen" : undefined,
  };
}

let pending: number | null = null;

/** Saves the window's frame once its moves and resizes settle. */
export function rememberFrame(id: string) {
  if (pending !== null) clearTimeout(pending);
  pending = setTimeout(() => {
    pending = null;
    const state = Window.get(id)?.state();
    if (!state?.display || state.minimized) return;
    const { bounds, mode } = state.placement;
    WindowFrame.remember(
      {
        x: bounds.origin.x,
        y: bounds.origin.y,
        width: bounds.size.width,
        height: bounds.size.height,
        fullScreen: mode === "fullScreen",
      },
      state.display.id,
      areas(),
    );
  }, SAVE_DELAY);
}

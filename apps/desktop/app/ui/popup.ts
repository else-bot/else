// The shadow of a popup NSH places against its trigger: a select's list, a
// hover card, a tooltip. On Linux NSH shows each in a popup surface of its
// own, and a compositor that blurs behind popups (Hyprland's
// `blur:popups`, on by default in Omarchy) darkens only the part of a soft
// shadow above its alpha cutoff, a hard dark band around the popup. There
// these popups keep their border and go without the shadow. Context menus
// are drawn in the window instead (`ContextMenu.tsx`) and keep theirs.
import { platform } from "nsh";

/** `shadow` (a shadow class) where popups can show it. */
export function popupShadow(shadow: string): string {
  return platform.os === "linux" ? "" : shadow;
}

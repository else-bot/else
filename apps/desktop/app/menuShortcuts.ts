// The application menu's shortcuts as key bindings: NSH 0.9 on Linux does
// not run a menu item's shortcut (see `ApplicationMenu`), so the window
// binds them itself.
import type { MenuItem } from "nsh/desktop";

/** The enabled items of `items`, submenus included, that have both a
 * shortcut and a command. */
export function shortcutCommands(items: readonly (MenuItem | null | undefined | false)[]): { shortcut: string; run: () => void }[] {
  return items.flatMap((item) => {
    if (!item || "type" in item || item.disabled) return [];
    if (item.submenu) return shortcutCommands(item.submenu);
    return item.shortcut && item.onSelect ? [{ shortcut: item.shortcut, run: item.onSelect }] : [];
  });
}

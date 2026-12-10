// The application menu: else.bot, Edit, Bot and Window, as the GPUI app has
// them. Each item's shortcut is its one binding (Command on macOS, Control
// elsewhere), and each calls the same command the buttons call.
import { cleanup, effect, keymap, platform } from "nsh";
import { Menu, type MenuItem } from "nsh/desktop";
import { link } from "else-native/session";
import { shortcutCommands } from "./menuShortcuts";
import { openSettings } from "./settings/sheet";
import {
  deletable,
  movable,
  deleteBot,
  details,
  loadOlder,
  moveToCategory,
  newBot,
  newCategory,
  selected,
  stopWork,
  toggleDetails,
  toggleFind,
} from "./store";

/** The menu's items for the window's state now. */
export function menuItems(): MenuItem[] {
  const connected = link().session !== 0;
  const bot = selected();
  const noBot = !connected || !bot;
  return [
    {
      label: "else.bot",
      submenu: [
        { role: "about", label: "About else.bot" },
        { type: "separator" },
        { label: "Settings…", shortcut: "mod+,", disabled: !connected, onSelect: () => openSettings() },
        { type: "separator" },
        { label: "Bot details", shortcut: "mod+shift+b", checked: details(), disabled: noBot, onSelect: toggleDetails },
        { type: "separator" },
        { role: "hide", label: "Hide else.bot" },
        { role: "hideOthers" },
        { role: "showAll" },
        { type: "separator" },
        { role: "quit", label: "Quit else.bot" },
      ],
    },
    {
      label: "Edit",
      submenu: [
        { role: "undo" },
        { role: "redo" },
        { type: "separator" },
        { role: "cut" },
        { role: "copy" },
        { role: "paste" },
        { role: "selectAll" },
        { type: "separator" },
        { label: "Find in Conversation", shortcut: "mod+f", disabled: noBot, onSelect: toggleFind },
      ],
    },
    {
      label: "Bot",
      submenu: [
        { label: "New Bot", shortcut: "mod+shift+n", disabled: !connected, onSelect: newBot },
        { label: "New Category", shortcut: "mod+shift+g", disabled: !connected, onSelect: newCategory },
        { label: "Move to Category…", shortcut: "mod+shift+m", disabled: noBot || !movable(bot), onSelect: () => moveToCategory() },
        { type: "separator" },
        { label: "Load Older Messages", shortcut: "mod+shift+up", disabled: noBot, onSelect: () => loadOlder() },
        { label: "Stop Work", shortcut: "mod+shift+x", disabled: noBot, onSelect: () => stopWork() },
        { type: "separator" },
        {
          label: "Delete Bot…",
          shortcut: "mod+shift+d",
          disabled: noBot || !deletable(bot),
          onSelect: () => deleteBot(),
        },
      ],
    },
    {
      label: "Window",
      submenu: [{ role: "minimize" }, { role: "zoom" }, { type: "separator" }, { role: "close", label: "Close Window" }],
    },
  ];
}

/** Sets the application menu while it is mounted, following the window's state. */
export function ApplicationMenu() {
  effect(() => Menu.setApplicationMenu(menuItems()));
  cleanup(() => Menu.setApplicationMenu(null));
  // NSH 0.9 on Linux shows no menu bar and does not run the menu's own
  // shortcuts (it activates the item's action from a window the menu is not
  // installed on), so the window binds them itself. The app's bindings come
  // before the menu's, so a later NSH that runs them still runs each once.
  if (platform.os === "linux") {
    effect(() => {
      for (const { shortcut, run } of shortcutCommands(menuItems())) keymap.bind(shortcut, () => run(), { when: "always" });
    });
  }
  return null;
}

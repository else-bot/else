// The menu items whose shortcuts the window binds on Linux.
import { expect, test } from "nsh/test";
import type { MenuItem } from "nsh/desktop";
import { shortcutCommands } from "./menuShortcuts";

const run = () => {};

test("an enabled item with a shortcut and a command is bound, in a submenu too", () => {
  const items = [
    { label: "Bot", submenu: [{ label: "New Bot", shortcut: "mod+shift+n", onSelect: run }] },
    { label: "Find", shortcut: "mod+f", onSelect: run },
  ];
  expect(shortcutCommands(items).map((c) => c.shortcut)).toEqual(["mod+shift+n", "mod+f"]);
});

test("a disabled item, a disabled submenu, a role and an item without a shortcut are not bound", () => {
  const items: (MenuItem | false)[] = [
    { label: "Stop Work", shortcut: "mod+shift+x", disabled: true, onSelect: run },
    { label: "Bot", disabled: true, submenu: [{ label: "New Bot", shortcut: "mod+shift+n", onSelect: run }] },
    { role: "quit" },
    { label: "Plain", onSelect: run },
    { type: "separator" },
    false,
  ];
  expect(shortcutCommands(items)).toEqual([]);
});

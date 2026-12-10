// Context menus on a fixture, for `ContextMenu.test.tsx`: the Target's
// secondary click opens a menu with a checked item, a disabled one and a
// submenu, and the last choice and close show as text.
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { MenuHost, showMenu } from "./ContextMenu";

const chosen = signal("none");
const closed = signal(0);

function open(at: { x: number; y: number }) {
  showMenu(
    [
      { label: "Rename", onSelect: () => chosen.set("rename") },
      { label: "Muted", checked: true, onSelect: () => chosen.set("muted") },
      { label: "Locked", disabled: true, onSelect: () => chosen.set("locked") },
      { type: "separator" },
      {
        label: "Move to",
        submenu: [
          { label: "Work", onSelect: () => chosen.set("work") },
          { label: "Home", onSelect: () => chosen.set("home") },
        ],
      },
    ],
    at,
  ).then(() => closed.set(closed() + 1));
}

mount(() => (
  <Window id="main" title="Menus" defaultSize={{ width: 640, height: 480 }}>
    {() => (
      <View class="flex-1 bg-background">
        <MenuHost>
          <View class="flex-1 p-6">
            <View
              accessibilityLabel="Target"
              onContextMenu={(e) => open(e.pagePosition)}
              class="size-20 bg-muted"
            />
            <View
              accessibilityLabel="Corner"
              onContextMenu={(e) => open(e.pagePosition)}
              class="absolute right-0 bottom-0 size-10 bg-muted"
            />
            <Text>{`chosen ${chosen()}`}</Text>
            <Text>{`closed ${closed()}`}</Text>
          </View>
        </MenuHost>
      </View>
    )}
  </Window>
));

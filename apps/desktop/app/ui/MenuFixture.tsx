// Context menus on a fixture, for `ContextMenu.test.tsx`: the Target's
// secondary click opens a menu with a checked item, a disabled one and a
// submenu, as Open's press does below it; the last choice and close show
// as text, and what happened in order.
import { mount, signal, Text, View, type ViewRef } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Window } from "nsh/desktop";
import { MenuHost, showMenu } from "./ContextMenu";

const chosen = signal("none");
const closed = signal(0);
const events = signal<string[]>([]);
const note = (event: string) => events.set([...events(), event]);
let button: ViewRef | undefined;

function open(at: { x: number; y: number } | ViewRef | undefined) {
  showMenu(
    [
      {
        label: "Rename",
        onSelect: () => {
          chosen.set("rename");
          note("selected");
        },
      },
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
  ).then(() => {
    closed.set(closed() + 1);
    note("closed");
  });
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
            <BaseButton
              ref={(node: ViewRef) => (button = node)}
              accessibilityLabel="Open"
              onPress={() => open(button)}
              class="mt-4 h-8 w-20 cursor-pointer bg-muted"
            />
            <Text>{`chosen ${chosen()}`}</Text>
            <Text>{`events ${events().join(",")}`}</Text>
            <Text>{`closed ${closed()}`}</Text>
          </View>
        </MenuHost>
      </View>
    )}
  </Window>
));

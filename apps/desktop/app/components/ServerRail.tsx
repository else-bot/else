// The server rail on the window's edge: one icon per saved server with a
// short name under it, in the order the owner drags them into (a line shows
// where one lands), and Add at
// the bottom. Each icon carries its server's unread replies (top right),
// the requests waiting on the owner (bottom left), and its health (bottom
// right); a server that does not answer shows its last counts dimmed. An
// arrow top left says it has an update, and a ring pulses while it
// connects or its bots wait on the owner.
// Primary+1…9 open the first nine; the hover card names each one's keys.
import { Animated, createAnimatedValue, effect, Easing, keymap, lifecycle, reduceMotion, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton, HoverCard } from "nsh/base";
import { isAvailable, type MenuItem } from "nsh/desktop";
import { showMenu } from "../ui/ContextMenu";
import { popupShadow } from "../ui/popup";
import type { ServerEntry } from "else-native";
import {
  detail,
  openServer,
  openServerDialog,
  openServerPage,
  openSlot,
  removeServer,
  servers,
  shiftServer,
  toggleSwitcher,
} from "../servers";
import { Servers } from "else-native";
import { Updates } from "else-native-desktop";
import { follow } from "else-native/session";
import { label } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { ServerIcon } from "./ServerIcon";
import { controlling } from "../computer";
import { hint, hintsShown } from "./serverKeys";

const ICON = 40;

/** Primary+1…9 and Primary+K, while the keys are the app's. */
function RailKeys() {
  keymap.bind({
    "mod+1": () => openSlot(1),
    "mod+2": () => openSlot(2),
    "mod+3": () => openSlot(3),
    "mod+4": () => openSlot(4),
    "mod+5": () => openSlot(5),
    "mod+6": () => openSlot(6),
    "mod+7": () => openSlot(7),
    "mod+8": () => openSlot(8),
    "mod+9": () => openSlot(9),
    "mod+k": toggleSwitcher,
  });
  return null;
}

export function ServerRail() {
  // A server is dragged over the rail: hover cards stay shut.
  const dragged = signal(false);
  return (
    <View role="list" accessibilityLabel="Servers" class="w-[76px] border-r border-sidebar-border bg-rail">
      <If when={!controlling()}>
        <RailKeys />
      </If>
      <View class="flex-1 gap-1 px-1.5 pt-2">
        {/* By address too: a server moved to another one is watched for its updates there. */}
        <Each of={servers()} key={(entry) => `${entry.id} ${entry.origin}`}>
          {(entry, at) => (
            <RailItem entry={entry()} at={at()} dragged={dragged()} onDrag={(on) => dragged.set(on)} />
          )}
        </Each>
      </View>
      <BaseButton
        onPress={() => openServerPage({ kind: "add" })}
        accessibilityLabel="Add a server"
        testID="rail-add"
        class="group mx-1.5 my-2 cursor-pointer items-center gap-[5px] rounded-[10px] py-2"
      >
        <View class="size-10 items-center justify-center rounded-[11px] border border-dashed border-border">
          <Icon name="plus" tone="muted" />
        </View>
        <Text class="text-[9.5px] text-muted-foreground group-hover:text-foreground">Add</Text>
      </BaseButton>
    </View>
  );
}

/** Where a server dragged over another lands: as GPUI's rail, below it
 * when it came from above, else above it. */
type Landing = "before" | "after";

/** What a dragged server carries; the sidebar's bots and categories drag
 * in the same window. */
type RailDrag = { kind: "server"; id: string };

const isRailDrag = (value: unknown): value is RailDrag => (value as RailDrag | null)?.kind === "server";

function RailItem(props: {
  entry: ServerEntry;
  at: number;
  dragged: boolean;
  onDrag: (over: boolean) => void;
}) {
  const entry = () => props.entry;
  const landing = signal<Landing | null>(null);
  // The saved server's release check, as GPUI's rail runs one for each.
  const update = follow<boolean>(Updates.available(props.entry.origin), false);
  const a11y = () =>
    [
      entry().name,
      entry().health === "connecting"
        ? "Connecting…"
        : update() && entry().health === "online"
          ? `${entry().status} · Update available`
          : entry().status,
      entry().summary,
    ]
      .filter(Boolean)
      .join(". ");
  const enter = (dragged: string) => {
    props.onDrag(true);
    const from = untracked(servers).findIndex((server) => server.id === dragged);
    landing.set(from < props.at ? "after" : "before");
  };
  const leave = () => {
    props.onDrag(false);
    landing.set(null);
  };
  const drop = (dragged: string) => {
    leave();
    Servers.reorder(dragged, entry().id).catch(alertProblem("Couldn't move the server"));
  };
  const button = (
    <BaseButton
      onPress={() => {
        Servers.remember(entry().id, null).catch(() => {});
        openServer(entry().id);
      }}
      onContextMenu={(e) => openServerMenu(entry(), props.at, e.pagePosition)}
      accessibilityLabel={a11y()}
      accessibilityState={{ selected: entry().active }}
      testID={`rail-${entry().id}`}
      class={`cursor-pointer items-center gap-2 rounded-[10px] px-0.5 pt-2 pb-[7px] ${
        entry().active ? "bg-selected" : "hover:bg-hover"
      }`}
    >
      <View>
        <Face entry={entry()} update={update() && entry().health === "online"} />
        <If when={hintsShown() ? entry().slot : null}>
          {(slot) => (
            <View
              accessibilityElementsHidden
              class="absolute -top-1.5 -left-1.5 h-4 items-center justify-center rounded-[5px] border border-border bg-popover px-1 shadow-sm"
            >
              <Text class="text-[10px] font-semibold text-popover-foreground">{hint(slot())}</Text>
            </View>
          )}
        </If>
      </View>
      <Text
        class={`line-clamp-1 w-[60px] text-center text-[9.5px] leading-[11px] ${
          entry().active ? "font-semibold text-foreground" : "text-muted-foreground"
        }`}
      >
        {entry().name}
      </Text>
    </BaseButton>
  );
  return (
    <View
      dragValue={{ kind: "server", id: entry().id } satisfies RailDrag}
      dragPreview={
        <View class="opacity-80">
          <ServerIcon face={entry().icon} size={ICON} />
        </View>
      }
      canDrop={(value) => isRailDrag(value) && value.id !== entry().id}
      onDragEnter={({ value }) => enter((value as RailDrag).id)}
      onDragLeave={leave}
      onDrop={({ value }) => isRailDrag(value) && drop(value.id)}
      class="data-dragging:opacity-50"
    >
      <If when={landing()}>
        {(at) => (
          <View class={`absolute inset-x-2 h-0.5 rounded-full bg-primary ${at() === "before" ? "-top-[3px]" : "-bottom-[3px]"}`} />
        )}
      </If>
      <HoverCard
        placement="right"
        align="start"
        offset={8}
        openDelay={400}
        open={props.dragged ? false : undefined}
        popupClass={`rounded-(--radius) border border-border bg-popover ${popupShadow("shadow-md")}`}
        trigger={button}
      >
        <RailCard entry={entry()} update={update() && entry().health === "online"} />
      </HoverCard>
    </View>
  );
}

/** The ring around an icon while it connects (primary, fast) or its bots
 * wait on the owner (warning, slow), breathing as GPUI's does; it holds
 * still with reduced motion and while the window is not in front. */
function PulseRing(props: { connecting: boolean; dim: boolean }) {
  const glow = createAnimatedValue(1);
  effect(() => {
    const moving = !reduceMotion() && lifecycle() === "active";
    const [period, floor] = props.connecting ? [900, 0.55] : [1800, 0.675];
    if (!moving) {
      glow.set(1);
      return;
    }
    const half = { duration: period / 2, easing: Easing.inOut(Easing.sin) };
    const breathe = Animated.loop(
      Animated.sequence([Animated.timing(glow, { toValue: floor, ...half }), Animated.timing(glow, { toValue: 1, ...half })]),
    );
    breathe.start();
    return () => breathe.stop();
  });
  return (
    <View
      accessibilityElementsHidden
      class={`absolute -top-1 -left-1 rounded-[14px] border-2 ${props.connecting ? "border-primary" : "border-warning"}`}
      style={{ width: ICON + 8, height: ICON + 8, opacity: props.dim ? 0.5 : glow }}
    />
  );
}

/** The icon with its badges. */
function Face(props: { entry: ServerEntry; update: boolean }) {
  const entry = () => props.entry;
  const dot = () => {
    switch (entry().health) {
      case "online":
        return "bg-success";
      case "unauthorized":
      case "incompatible":
        return "bg-warning";
      default:
        return "";
    }
  };
  return (
    <View style={{ width: ICON, height: ICON }}>
      <If when={entry().health === "connecting" || entry().waiting > 0}>
        <PulseRing connecting={entry().health === "connecting"} dim={entry().stale && entry().health !== "connecting"} />
      </If>
      <View class={entry().health === "offline" && !entry().active ? "opacity-60" : ""}>
        <ServerIcon face={entry().icon} size={ICON} />
      </View>
      <If when={props.update}>
        <View
          accessibilityElementsHidden
          class="absolute -top-[5px] -left-[5px] rounded-full bg-rail p-[2px]"
        >
          <View class="size-3.5 items-center justify-center rounded-full bg-primary">
            <Icon name="arrow-up" tone="on-primary" size="2xs" />
          </View>
        </View>
      </If>
      <If when={entry().unreadLabel}>
        {(count) => (
          <View
            class={`absolute -top-2 -right-[9px] h-5 min-w-5 items-center justify-center rounded-full border-2 border-rail px-1 ${
              entry().stale ? "bg-muted" : "bg-destructive"
            }`}
          >
            <Text
              class={`text-[10px] leading-4 font-bold ${
                entry().stale ? "text-muted-foreground" : "text-destructive-foreground"
              }`}
            >
              {count()}
            </Text>
          </View>
        )}
      </If>
      <If when={entry().waiting > 0}>
        <View
          class={`absolute -bottom-2 -left-[9px] h-5 min-w-5 flex-row items-center justify-center gap-px rounded-full border-2 border-rail px-1 ${
            entry().stale ? "bg-muted" : "bg-warning"
          }`}
        >
          <Icon name="hand" size="2xs" tone={entry().stale ? "muted" : "background"} />
          <Text class={`text-[10px] leading-4 font-bold ${entry().stale ? "text-muted-foreground" : "text-background"}`}>
            {entry().waiting}
          </Text>
        </View>
      </If>
      <View
        accessibilityElementsHidden
        class={`absolute -right-[3px] -bottom-[3px] size-3.5 items-center justify-center rounded-full bg-rail`}
      >
        <View
          class={`size-2 rounded-full ${dot() || "border-[1.5px] border-muted-foreground"} ${
            entry().health === "connecting" || entry().health === "checking" ? "opacity-60" : ""
          }`}
        />
      </View>
    </View>
  );
}

/** The hover card: name, health, what the bots want, address and keys. */
function RailCard(props: { entry: ServerEntry; update: boolean }) {
  const entry = () => props.entry;
  const more = () => Math.max(entry().requests.length - 3, 0);
  return (
    <View class="max-w-[260px] gap-1 px-3 py-2">
      <View class="flex-row items-center gap-2">
        <Text class="text-[13px] font-semibold text-popover-foreground">{entry().name}</Text>
        <If when={entry().slot}>
          {(slot) => <Text class="text-[11px] text-faint-foreground">{label(`mod+${slot()}`)}</Text>}
        </If>
      </View>
      <Text class="text-xs text-muted-foreground">{entry().health === "connecting"
          ? "Connecting…"
          : props.update
            ? `${entry().status} · Update available${detail(entry()).slice(entry().status.length)}`
            : detail(entry())}</Text>
      <If when={entry().problem}>{(why) => <Text class="line-clamp-2 text-xs text-destructive">{why()}</Text>}</If>
      {entry()
        .requests.slice(0, 3)
        .map((request) => (
          <Text class="text-xs text-warning">{request}</Text>
        ))}
      <If when={more() > 0}>
        <Text class="text-xs text-muted-foreground">{`and ${more()} more`}</Text>
      </If>
      <Text class="text-[11px] text-faint-foreground">{entry().host}</Text>
    </View>
  );
}

/** A server's menu: its icon, its connection, its place, removing it. */
async function openServerMenu(entry: ServerEntry, at: number, position?: { x: number; y: number }) {
  if (!isAvailable) return;
  const count = servers().length;
  const items: MenuItem[] = [
    { label: "Change icon…", onSelect: () => openServerDialog({ kind: "icon", server: entry.id }) },
    { label: "Edit connection…", onSelect: () => openServerPage({ kind: "edit", server: entry.id }) },
    { label: "Check now", onSelect: () => Servers.recheck(entry.id).catch(() => {}) },
    { type: "separator" },
    { label: "Move up", disabled: at === 0, onSelect: () => shiftServer(entry.id, -1) },
    { label: "Move down", disabled: at + 1 >= count, onSelect: () => shiftServer(entry.id, 1) },
    { type: "separator" },
    { label: "Remove connection…", onSelect: () => removeServer(entry) },
  ];
  await showMenu(items, position);
}

// The Primary+K quick switcher, as the GPUI app draws it: one search over
// every saved server and the bots last seen on each (an offline server's
// too), ranked in Rust with the recently opened first, under "Recent" while
// nothing is typed. ↑ and ↓ (Ctrl+P and Ctrl+N) move, Enter opens, Tab on a
// server searches within it, Esc closes or leaves that server; the footer
// says so.
import { cleanup, computed, effect, keymap, Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton, Dialog as BaseDialog, Input } from "nsh/base";
import { BotAvatar, type SwitcherOutcome, type SwitcherRow, Servers } from "else-native";
import { activeServer, openBot, openServer, servers, switcher } from "../servers";
import { useModal } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { ServerIcon } from "./ServerIcon";
import { pointerOff, pointerOn } from "./warm";

/** Opens what a key or a pick chose. */
function follow(outcome: SwitcherOutcome) {
  if (!outcome.server) return;
  if (outcome.bot) openBot(outcome.server, outcome.bot);
  else openServer(outcome.server);
}

function press(key: string) {
  Servers.switcherKey(key).then(follow, () => {});
}

// Whether it shows, changing only when that does: the search field must
// not be made again while the owner types.
const open = computed(() => switcher().open);

export function QuickSwitcher() {
  useModal(open);
  return (
    <BaseDialog
      open={open()}
      onOpenChange={(e) => e.open || Servers.closeSwitcher()}
      accessibilityLabel="Quick switcher"
      animation="fade"
      backdropClass="bg-scrim"
      class="mx-auto mt-[72px] w-[500px] max-w-[92%] overflow-hidden rounded-(--radius-lg) border border-border bg-popover shadow-lg"
    >
      <If when={open()}>
        <Body />
      </If>
    </BaseDialog>
  );
}

function Body() {
  // The field keeps its own text; Rust searches what it holds.
  const query = signal("");
  // The highlighted bot of the server in use preloads its chat, as GPUI's
  // switcher does, once the highlight rests on it.
  const highlighted = computed(() => {
    const row = switcher().rows[switcher().selected];
    return row?.bot && row.server === activeServer()?.id ? row.bot : null;
  });
  effect(() => {
    const bot = highlighted();
    if (bot) pointerOn(bot);
    else pointerOff();
  });
  cleanup(pointerOff);
  keymap.bind(
    {
      down: () => press("down"),
      up: () => press("up"),
      "ctrl+n": () => press("down"),
      "ctrl+p": () => press("up"),
      enter: () => press("enter"),
      escape: () => press("escape"),
      tab: () => {
        // Tab on a server searches within it, from an empty query.
        if (switcher().rows[switcher().selected]?.kind === "server") query.set("");
        press("tab");
      },
    },
    { when: "always" },
  );
  return (
    <View>
      <View class="h-12 flex-row items-center gap-2 border-b border-border px-3">
        <Icon name="search" tone="muted" size="md" />
        <If when={switcher().scope}>
          {(scope) => (
            <View class="flex-row items-center gap-1 rounded-(--radius) bg-secondary py-0.5 pr-2 pl-1">
              <If when={servers().find((s) => s.name === scope())}>
                {(entry) => <ServerIcon face={entry().icon} size={16} />}
              </If>
              <Text class="text-sm text-foreground">{scope()}</Text>
              <Icon name="chevron-right" tone="foreground" size="xs" />
            </View>
          )}
        </If>
        <Input
          value={query()}
          onChange={({ value }) => {
            query.set(value);
            Servers.switcherSearch(value);
          }}
          onKeyPress={({ key }) => {
            if (key !== "Backspace" || query() !== "") return;
            // Leaving a server's scope empties the search.
            Servers.switcherKey("backspace").then(follow, () => {});
          }}
          placeholder={switcher().placeholder}
          autoFocus
          autoCapitalize="none"
          autoCorrect={false}
          accessibilityLabel="Search bots and servers"
          testID="switcher-input"
          class="h-10 flex-1 text-base text-popover-foreground"
        />
      </View>
      {() => {
        const rows = switcher().rows;
        if (rows.length === 0) {
          return (
            <View class="px-4 py-6">
              <Text class="text-center text-sm text-muted-foreground" testID="switcher-empty">
                {switcher().empty}
              </Text>
            </View>
          );
        }
        return (
          <View class="p-1">
            <If when={switcher().heading}>
              {(heading) => (
                <Text class="px-3 pt-2 pb-1 text-xs font-semibold text-muted-foreground">{heading()}</Text>
              )}
            </If>
            <Scroll class="max-h-[320px]" accessibilityLabel="Bots and servers">
              {rows.map((row, at) => (
                <Row row={row} at={at} scoped={switcher().scope !== null} />
              ))}
            </Scroll>
          </View>
        );
      }}
      <View class="flex-row items-center gap-4 border-t border-border px-3 py-[7px]">
        <Hint keys={["↑", "↓"]} label="Move" />
        <Hint keys={["↩"]} label="Open" />
        <If when={switcher().scope === null}>
          <Hint keys={["Tab"]} label="Search in server" />
        </If>
        <View class="flex-1" />
        <Hint keys={["⎋"]} label={switcher().scope === null ? "Close" : "Leave server"} />
      </View>
    </View>
  );
}

/** A key as the GPUI app's `Kbd` draws it. */
function Kbd(props: { label: string }) {
  return (
    <View class="h-[18px] min-w-[18px] items-center justify-center rounded-[4px] border border-border bg-background px-1">
      <Text class="text-[11px] text-muted-foreground">{props.label}</Text>
    </View>
  );
}

/** Keys and what they do, in the footer. */
function Hint(props: { keys: string[]; label: string }) {
  return (
    <View class="flex-row items-center gap-1">
      {props.keys.map((key) => (
        <Kbd label={key} />
      ))}
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
    </View>
  );
}

function Row(props: { row: SwitcherRow; at: number; scoped: boolean }) {
  const row = () => props.row;
  const server = () => servers().find((s) => s.id === row().server);
  return (
    <BaseButton
      onPress={() => Servers.switcherPick(props.at).then(follow, () => {})}
      onMouseEnter={() => Servers.switcherHover(props.at)}
      accessibilityLabel={`${row().name}, ${row().detail}`}
      accessibilityState={{ selected: row().selected }}
      testID={`switcher-row-${props.at}`}
      class={`h-10 cursor-pointer flex-row items-center gap-3 rounded-(--radius) px-2 ${
        row().selected ? "bg-accent" : ""
      }`}
    >
      <View class={row().dim ? "opacity-55" : ""}>
        <If
          when={row().kind === "bot"}
          else={<If when={server()}>{(entry) => <ServerIcon face={entry().icon} size={24} />}</If>}
        >
          <BotAvatar shape={row().avatarShape} color={row().avatarColor} size={24} />
        </If>
      </View>
      <View class={`flex-1 ${row().dim ? "opacity-55" : ""}`}>
        <Marked text={row().name} marks={row().marks} />
      </View>
      <View class="flex-row items-center gap-2">
        <Text class="text-xs text-muted-foreground">{row().detail}</Text>
        <If when={row().selected && row().kind === "server" && !props.scoped}>
          <View class="flex-row items-center gap-1">
            <Kbd label="Tab" />
            <Text class="text-xs text-muted-foreground">Search in</Text>
          </View>
        </If>
        <If when={row().selected}>
          <Kbd label="↩" />
        </If>
      </View>
    </BaseButton>
  );
}

/** `text` with the characters the search matched in bold. */
function Marked(props: { text: string; marks: number[] }) {
  const parts = () => {
    const marked = new Set(props.marks);
    const out: { text: string; on: boolean }[] = [];
    [...props.text].forEach((char, at) => {
      const on = marked.has(at);
      const last = out[out.length - 1];
      if (last && last.on === on) last.text += char;
      else out.push({ text: char, on });
    });
    return out;
  };
  return (
    <Text class="line-clamp-1 text-sm text-popover-foreground">
      {() => parts().map((part) => <Text class={part.on ? "font-semibold text-foreground" : ""}>{part.text}</Text>)}
    </Text>
  );
}

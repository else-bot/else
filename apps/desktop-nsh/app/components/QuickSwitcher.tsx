// The Primary+K quick switcher: one search over every saved server and the
// bots last seen on each (an offline server's too), ranked in Rust with the
// recently opened first. ↑ and ↓ (Ctrl+P and Ctrl+N) move, Enter opens,
// Tab on a server searches within it, Esc closes or leaves that server.
import { computed, keymap, signal, Text, View } from "nsh";
import { Button as BaseButton, Dialog as BaseDialog, Input } from "nsh/base";
import { BotAvatar, type SwitcherOutcome, type SwitcherRow, Servers } from "else-native";
import { openBot, openServer, servers, switcher } from "../servers";
import { useModal } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { ServerIcon } from "./ServerIcon";

const PLACEHOLDER = "Open a bot or server…";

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
      backdropClass="bg-transparent"
      class="mx-auto mt-20 w-[500px] max-w-full overflow-hidden rounded-(--radius-lg) border border-border bg-popover shadow-xl"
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
      <View class="h-11 flex-row items-center gap-2 border-b border-border px-3">
        <Icon name="search" tone="muted" />
        <If when={switcher().scope}>
          {(scope) => (
            <View class="rounded-(--radius) bg-secondary px-1.5 py-0.5">
              <Text class="text-xs font-medium text-foreground">{scope()}</Text>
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
          placeholder={PLACEHOLDER}
          autoFocus
          autoCapitalize="none"
          autoCorrect={false}
          accessibilityLabel="Search bots and servers"
          testID="switcher-input"
          class="h-10 flex-1 text-[14px] text-popover-foreground"
        />
      </View>
      <View class="max-h-[320px] p-1">
        {() => {
          const rows = switcher().rows;
          if (rows.length === 0) {
            return (
              <View class="items-center py-6">
                <Text class="text-xs text-muted-foreground">
                  {query() ? "No bot or server matches." : "Type to find a bot or server."}
                </Text>
              </View>
            );
          }
          return rows.map((row, at) => <Row row={row} at={at} />);
        }}
      </View>
    </View>
  );
}

function Row(props: { row: SwitcherRow; at: number }) {
  const row = () => props.row;
  const server = () => servers().find((s) => s.id === row().server);
  return (
    <BaseButton
      onPress={() => Servers.switcherPick(props.at).then(follow, () => {})}
      onMouseEnter={() => Servers.switcherHover(props.at)}
      accessibilityLabel={row().kind === "bot" ? `${row().name}, ${row().serverName}` : `${row().name}, server`}
      accessibilityState={{ selected: row().selected }}
      testID={`switcher-row-${props.at}`}
      class={`h-10 cursor-pointer flex-row items-center gap-2.5 rounded-(--radius) px-2 ${
        row().selected ? "bg-selected" : ""
      }`}
    >
      <If
        when={row().kind === "bot"}
        else={<If when={server()}>{(entry) => <ServerIcon face={entry().icon} size={24} />}</If>}
      >
        <BotAvatar shape={row().avatarShape} color={row().avatarColor} size={24} />
      </If>
      <Marked text={row().name} marks={row().marks} />
      <View class="flex-1" />
      <Text class="text-xs text-muted-foreground">
        {row().kind === "bot" ? row().serverName : server()?.health === "online" || server()?.active ? "Server" : "Server · offline"}
      </Text>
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
    <Text class="line-clamp-1 shrink text-[13px] text-popover-foreground">
      {() => parts().map((part) => <Text class={part.on ? "font-semibold text-primary" : ""}>{part.text}</Text>)}
    </Text>
  );
}

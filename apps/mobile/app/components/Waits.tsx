// What the bot waits on, docked above the composer: background jobs on MCP
// servers, its computer or the owner's machine, and tasks it handed to other bots. Each row can
// be stopped on its own; the turn's update removes it. The tray is Rust's
// (`else-native`'s `Waits`).
import { type Accessor, Image, signal, Text, token, View } from "nsh";
import { Button } from "nsh/base";
import { Chats, type WaitItem, type WaitTray, Waits } from "else-native";
import chevronDown from "../../assets/chevron-down.svg";
import { useScope } from "else-native/scope";

const NONE: WaitTray = { header: null, waits: [] };

/** The tray of `bot`'s chat, live; it keeps the chat open while it lives. */
function useTray(bot: string, name: string): Accessor<WaitTray> {
  return useScope(
    () => Chats.open(bot),
    (lease) => Waits.tray(lease, name),
    (lease) => Chats.close(lease),
    NONE,
  ).state;
}

export function WaitsTray(props: { bot: string; name: string }) {
  const tray = useTray(props.bot, props.name);
  const open = signal(true);
  return (
    <If when={tray().header}>
      {(title) => (
        <View class="mx-3 mb-2 gap-2 rounded-[14px] border border-border bg-card px-3 py-2">
          <View
            role="button"
            accessibilityLabel={title()}
            onPress={() => open.set(!open())}
            class="min-h-7 flex-row items-center gap-2 active:opacity-60"
          >
            <Text class="line-clamp-1 flex-1 text-[15px] font-semibold text-foreground">{title()}</Text>
            <Image
              src={chevronDown}
              class="size-[13px]"
              style={{ tintColor: token("primary"), transform: [{ rotate: open() ? "180deg" : "0deg" }] }}
            />
          </View>
          <If when={open()}>
            <View class="gap-2">
              {tray().waits.map((wait) => (
                <WaitRow bot={props.bot} wait={wait} />
              ))}
            </View>
          </If>
        </View>
      )}
    </If>
  );
}

function WaitRow(props: { bot: string; wait: WaitItem }) {
  const wait = () => props.wait;
  return (
    <View class="flex-row items-center gap-3">
      <View class="flex-1 gap-0.5">
        <Text class="line-clamp-2 text-[15px] leading-5 text-foreground">{wait().title}</Text>
        <If when={wait().status}>
          {(status) => <Text class="line-clamp-1 text-[13px] text-muted-foreground">{status()}</Text>}
        </If>
        <If when={wait().output}>
          {(output) => <Text class="line-clamp-2 font-mono text-[12px] text-muted-foreground">{output()}</Text>}
        </If>
        <If when={wait().problem}>{(problem) => <Text class="text-[13px] text-destructive">{problem()}</Text>}</If>
      </View>
      <If when={wait().stoppable}>
        <Button
          onPress={() => Waits.stop(props.bot, wait().id)}
          disabled={wait().stopping}
          accessibilityLabel="Stop waiting"
          class="px-2 py-1 active:opacity-50 disabled:opacity-45"
        >
          <Text class="text-[15px] font-semibold text-destructive">{wait().stopping ? "Stopping…" : "Stop"}</Text>
        </Button>
      </If>
    </View>
  );
}

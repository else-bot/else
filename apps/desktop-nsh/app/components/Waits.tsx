// What the bot waits on, docked above the composer: background jobs and
// tasks it handed to other bots, each stoppable on its own (`Waits`).
import { type Accessor, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Chats, type WaitItem, type WaitTray, Waits } from "else-native";
import { useScope } from "else-native/scope";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";

const NONE: WaitTray = { header: null, waits: [] };

function useTray(bot: string, name: () => string): Accessor<WaitTray> {
  return useScope(
    () => Chats.openReadWhenSeen(bot),
    (lease) => Waits.tray(lease, name()),
    (lease) => Chats.close(lease),
    NONE,
  ).state;
}

export function WaitsTray(props: { bot: string; name: string }) {
  const tray = useTray(props.bot, () => props.name);
  const open = signal(true);
  return (
    <If when={tray().header}>
      {(title) => (
        <View class="w-full items-center px-6">
          <View class="mb-2 w-full max-w-[760px] gap-2 rounded-(--radius-lg) border border-border bg-card px-3 py-2">
            <BaseButton
              onPress={() => open.update((now) => !now)}
              accessibilityLabel={title()}
              accessibilityState={{ expanded: open() }}
              class="min-h-6 cursor-pointer flex-row items-center gap-2"
            >
              <Icon name="hourglass" tone="muted" size="xs" />
              <Text class="line-clamp-1 flex-1 text-[13px] font-medium text-foreground">{title()}</Text>
              <Icon name={open() ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
            </BaseButton>
            <If when={open()}>
              <View class="gap-2">
                {tray().waits.map((wait) => (
                  <WaitRow bot={props.bot} wait={wait} />
                ))}
              </View>
            </If>
          </View>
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
        <Text class="line-clamp-2 text-[13px] leading-5 text-foreground">{wait().title}</Text>
        <If when={wait().status}>
          {(status) => <Text class="line-clamp-1 text-xs text-muted-foreground">{status()}</Text>}
        </If>
        <If when={wait().problem}>{(problem) => <Text class="text-xs text-destructive">{problem()}</Text>}</If>
      </View>
      <If when={wait().stoppable}>
        <Button
          label={wait().stopping ? "Stopping…" : "Stop"}
          size="sm"
          variant="quiet-destructive"
          disabled={wait().stopping}
          accessibilityLabel="Stop waiting"
          onPress={() => Waits.stop(props.bot, wait().id)}
        />
      </If>
    </View>
  );
}

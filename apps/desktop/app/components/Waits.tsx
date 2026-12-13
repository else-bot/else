// What the bot waits on, docked above the composer: background jobs on MCP
// servers, its computer or the owner's machine, and tasks it handed to other
// bots, each stoppable on its own (`Waits`). A row opens to its details: what
// wakes the bot, what it checks, its link and its last result.
import { type Accessor, openUrl, signal, Text, View } from "nsh";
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
  const open = signal(false);
  const raw = signal(false);
  const opens = () => wait().details.length > 0 || !!wait().link || !!wait().lastResult;
  return (
    <View class="gap-1.5">
      <View class="flex-row items-start gap-3">
        <BaseButton
          onPress={() => open.update((now) => !now)}
          disabled={!opens()}
          accessibilityLabel={wait().title}
          accessibilityState={{ expanded: open() }}
          class={`flex-1 flex-row items-start gap-2 ${opens() ? "cursor-pointer" : ""}`}
        >
          <View class="flex-1 gap-0.5">
            <Text class="line-clamp-2 text-[13px] leading-5 text-foreground">{wait().title}</Text>
            <If when={wait().source}>
              {(source) => <Text class="line-clamp-1 text-xs text-muted-foreground">{source()}</Text>}
            </If>
            <If when={wait().status}>
              {(status) => <Text class="line-clamp-1 text-xs text-muted-foreground">{status()}</Text>}
            </If>
            <If when={wait().output}>
              {(output) => <Text class="line-clamp-3 font-mono text-[11px] text-muted-foreground">{output()}</Text>}
            </If>
            <If when={wait().problem}>{(problem) => <Text class="text-xs text-destructive">{problem()}</Text>}</If>
          </View>
          <If when={opens()}>
            <View class="h-5 justify-center">
              <Icon name={open() ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
            </View>
          </If>
        </BaseButton>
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
      <If when={open()}>
        <View class="gap-1">
          {wait().details.map((detail) => (
            <View class="flex-row items-start gap-2">
              <Text class="w-[76px] text-xs text-muted-foreground">{detail.label}</Text>
              <Text class={`flex-1 text-xs text-foreground ${detail.mono ? "font-mono" : ""}`}>{detail.value}</Text>
            </View>
          ))}
          <If when={wait().link || wait().lastResult}>
            <View class="flex-row gap-1">
              <If when={wait().link}>
                {(url) => (
                  <Button
                    label="Open link"
                    icon="external-link"
                    size="sm"
                    variant="ghost"
                    accessibilityLabel={`Open ${url()}`}
                    onPress={() => openUrl(url()).catch(() => {})}
                  />
                )}
              </If>
              <If when={wait().lastResult}>
                <Button
                  label={raw() ? "Hide last result" : "Show last result"}
                  size="sm"
                  variant="ghost"
                  onPress={() => raw.update((now) => !now)}
                />
              </If>
            </View>
          </If>
          <If when={raw() ? wait().lastResult : null}>
            {(result) => <Text class="font-mono text-xs text-foreground">{result()}</Text>}
          </If>
        </View>
      </If>
    </View>
  );
}

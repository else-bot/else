// Settings › Usage: how much of each AI subscription is used, a gauge per
// limit window, and each bot's share of its provider's use, read every 10
// seconds while the pane shows. The Settings sheet (another component)
// lays the pane out; this is the pane alone. The state is Rust's
// (`UsagePane`).
import { effect, Text, untracked, View } from "nsh";
import { BotAvatar, type BotRow, UsagePane as Pane, type UsageState } from "else-native";
import { useScope } from "else-native/scope";
import { Button } from "../ui/Button";
import { Segments } from "../ui/Segments";
import { SectionLabel } from "../ui/Text";
import { Bar, Empty, PaneHeading, Refresh } from "./paneKit";
import { settingsUsageBot } from "./sheet";

const EMPTY: UsageState = {
  view: "loading",
  error: null,
  providers: [],
  provider: null,
  gauges: [],
  noLimits: null,
  reported: null,
  table: null,
};

/** The pane. `onClose` leaves Settings for the chat, from the empty state. */
export function UsagePane(props: { onClose?: () => void }) {
  const scope = useScope(() => Pane.open(), (lease) => Pane.state(lease), (lease) => Pane.close(lease), EMPTY);
  const state = (): UsageState => scope.state();
  const act = (call: () => Promise<void>) => call().catch(() => {});
  // Opened from a bot's details: once the pane is open, it shows that bot.
  const bot = untracked(settingsUsageBot);
  let focused = false;
  effect(() => {
    if (focused || !bot || state().view === "loading") return;
    focused = true;
    act(() => Pane.focusBot(bot));
  });
  return (
    <View class="gap-5" testID="usage-pane">
      <PaneHeading title="Usage" detail="How much of each AI subscription is used, and which bots use it." />
      <If when={scope.failed() ?? state().error}>
        {(why) => <Refresh text={why()} onRetry={() => act(() => Pane.retry())} />}
      </If>
      {() => {
        switch (state().view) {
          case "loading":
            return <Text class="text-sm text-muted-foreground">Loading usage…</Text>;
          case "empty":
            return (
              <View class="items-center gap-3">
                <Empty icon="gauge" title="No usage yet" detail="Run a bot turn to see usage by provider and bot." />
                <If when={props.onClose}>{(close) => <Button label="Back to chat" onPress={close()} />}</If>
              </View>
            );
          case "ready":
            return <Report state={state()} act={act} />;
          default:
            return null;
        }
      }}
    </View>
  );
}

function Report(props: { state: UsageState; act: (call: () => Promise<void>) => void }) {
  const state = () => props.state;
  return (
    <View class="gap-5">
      <Segments
        label="Provider"
        value={state().provider ?? ""}
        onChange={(id) => props.act(() => Pane.chooseProvider(id))}
        items={state().providers.map((provider) => ({
          value: provider.value,
          label: provider.label,
          testID: `usage-provider-${provider.value}`,
        }))}
      />
      <If when={state().noLimits}>{(text) => <Text class="text-xs text-muted-foreground">{text()}</Text>}</If>
      <If when={state().gauges.length > 0}>
        <View class="flex-row items-stretch gap-3">
          {state().gauges.map((gauge) => (
            <View class="min-w-0 flex-1 gap-3 rounded-(--radius-lg) bg-background p-4">
              <Text class="text-xs text-muted-foreground">{gauge.title}</Text>
              <Text class="text-[30px] font-semibold text-foreground">{gauge.used}</Text>
              <Bar percent={gauge.percent} tone={gauge.tone} />
              <If when={gauge.resets}>{(text) => <Text class="text-xs text-muted-foreground">{text()}</Text>}</If>
              <If when={gauge.split}>{(text) => <Text class="text-xs text-muted-foreground">{text()}</Text>}</If>
            </View>
          ))}
        </View>
      </If>
      <If when={state().reported}>{(text) => <Text class="text-xs text-muted-foreground">{text()}</Text>}</If>
      <If when={state().table}>
        {(table) => (
          <View class="gap-1">
            <View class="flex-row items-center justify-between gap-3">
              <SectionLabel text={table().heading} />
              <If when={table().periods.length > 1}>
                <Segments
                  label="Limit window"
                  value={table().period}
                  onChange={(minutes) => props.act(() => Pane.choosePeriod(minutes))}
                  items={table().periods.map((period) => ({ value: period.value, label: period.label }))}
                />
              </If>
            </View>
            <View class="mb-2">
              {table().notes.map((note) => (
                <Text class="text-xs text-muted-foreground">{note}</Text>
              ))}
            </View>
            <View class="flex-row gap-3 border-b border-border/50 pb-1">
              <View class="w-6" />
              <Text class="w-[180px] text-xs text-muted-foreground">Bot</Text>
              <View class="flex-1" />
              <Text class="w-[124px] text-right text-xs text-muted-foreground">Share of bots' use</Text>
            </View>
            <If when={table().rows.length === 0}>
              <Text class="py-4 text-sm text-muted-foreground">No bot use in this period.</Text>
            </If>
            {table().rows.map((row) => (
              <Row row={row} onPress={() => props.act(() => Pane.toggleBot(row.bot))} />
            ))}
            <If when={table().more}>
              {(label) => (
                <View
                  role="button"
                  accessibilityLabel={label()}
                  class="cursor-pointer py-3"
                  onPress={() => props.act(() => Pane.toggleMore())}
                >
                  <Text class="text-xs text-primary">{label()}</Text>
                </View>
              )}
            </If>
          </View>
        )}
      </If>
    </View>
  );
}

function Row(props: { row: BotRow; onPress: () => void }) {
  const row = () => props.row;
  return (
    <View>
      <View
        role="button"
        accessibilityLabel={`Show sources for ${row().name}`}
        accessibilityState={{ expanded: row().expanded }}
        onPress={props.onPress}
        class="cursor-pointer flex-row items-center gap-3 border-b border-border/50 py-1.5 hover:bg-hover"
      >
        <View class="w-6 items-center">
          <If
            when={row().avatarShape}
            else={
              <View class="size-6 items-center justify-center rounded-full bg-secondary">
                <Text class="text-xs font-semibold text-muted-foreground">{row().initial}</Text>
              </View>
            }
          >
            {(shape) => <BotAvatar shape={shape()} color={row().avatarColor ?? "gray"} size={24} />}
          </If>
        </View>
        <Text class="line-clamp-1 w-[180px] text-[13px] text-foreground">{row().name}</Text>
        <View class="min-w-0 flex-1">
          <View class="h-1.5 rounded-sm bg-primary" style={{ width: `${row().share * 100}%` }} />
        </View>
        <Text class="w-[124px] text-right text-[13px] font-semibold text-foreground">{row().shareLabel}</Text>
      </View>
      <If when={row().sources}>
        {(text) => <Text class="pb-3 pl-9 text-xs text-muted-foreground">{text()}</Text>}
      </If>
    </View>
  );
}

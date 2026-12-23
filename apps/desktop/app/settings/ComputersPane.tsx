// Settings › Computers: each bot's computer, what it uses, whether it runs
// the latest image, and the upgrade queue, read every 3 seconds while the
// pane shows. The Settings sheet (another component) lays the pane out;
// this is the pane alone. The state is Rust's (`ComputersPane`).
import { Text, View } from "nsh";
import { BotAvatar, type ComputerCard, ComputersPane as Pane, type ComputersState } from "else-native";
import { useScope } from "else-native/scope";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { Bar, Empty, Notice, PaneHeading, RequestProblem, TONE_BG, TONE_TEXT } from "./paneKit";

const EMPTY: ComputersState = {
  view: "loading",
  error: null,
  summary: "",
  serverDisk: null,
  queue: null,
  action: null,
  actionKind: "",
  actionDisabled: true,
  computers: [],
  request: { busy: false, problem: null, unconfirmed: false },
};

/** The pane. `onClose` leaves Settings for the chat, from the empty state. */
export function ComputersPane(props: { onClose?: () => void }) {
  const scope = useScope(() => Pane.open(), (lease) => Pane.state(lease), (lease) => Pane.close(lease), EMPTY);
  const state = (): ComputersState => scope.state();
  const command = (kind: string, bot: string | null = null) => Pane.command(kind, bot).catch(() => {});
  return (
    <View class="gap-5" testID="computers-pane">
      <PaneHeading
        title="Computers"
        detail="Each bot's computer, what it uses, and whether it runs the latest image. Upgrading keeps the bot's files and installed packages."
        action={
          <If when={state().view === "ready" ? state().action : null}>
            {(label) => (
              <Button
                label={label()}
                icon={state().actionKind === "cancel" ? "x" : "arrow-up"}
                variant={state().actionKind === "cancel" ? "secondary" : "primary"}
                size="sm"
                disabled={state().actionDisabled}
                onPress={() => command(state().actionKind)}
                testID="computers-upgrade-all"
              />
            )}
          </If>
        }
      />
      <If when={scope.failed() ?? state().error}>{(why) => <Text class="text-xs text-destructive">{why()}</Text>}</If>
      <RequestProblem problem={state().request.problem} unconfirmed={state().request.unconfirmed} />
      {() => {
        switch (state().view) {
          case "loading":
            return <Text class="text-sm text-muted-foreground">Loading computers…</Text>;
          case "unavailable":
            return <Text class="text-sm text-muted-foreground">Computers are not available on this server.</Text>;
          case "empty":
            return (
              <View class="items-center gap-3">
                <Empty icon="laptop" title="No computers yet" detail="A bot gets a computer the first time it needs one." />
                <If when={props.onClose}>{(close) => <Button label="Back to chat" onPress={close()} />}</If>
              </View>
            );
          case "ready":
            return (
              <View class="gap-3">
                <Text class="text-xs text-muted-foreground">{state().summary}</Text>
                <If when={state().serverDisk}>{(disk) => <Notice text={disk().text} tone={disk().tone} />}</If>
                <If when={state().queue}>
                  {(line) => (
                    <View class="flex-row items-start gap-2 rounded-(--radius) bg-secondary p-2.5">
                      {/* As tall as the line beside it, so the spinner centers on the first one. */}
                      <View class="h-[18px] justify-center">
                        <View class="animate-spin">
                          <Icon name="loader-circle" tone="primary" size="xs" />
                        </View>
                      </View>
                      <Text class="flex-1 text-xs leading-[18px] text-muted-foreground">{line()}</Text>
                    </View>
                  )}
                </If>
                <View class="gap-2.5">
                  {state().computers.map((card) => (
                    <Card card={card} busy={state().request.busy} onUpgrade={() => command("upgrade", card.bot)} />
                  ))}
                </View>
                <Text class="text-xs text-muted-foreground">Stats refresh every 3 seconds while this page is open.</Text>
              </View>
            );
          default:
            return null;
        }
      }}
    </View>
  );
}

function Card(props: { card: ComputerCard; busy: boolean; onUpgrade: () => void }) {
  const card = () => props.card;
  return (
    <View
      class={`gap-3 rounded-(--radius-lg) border bg-card p-3.5 ${card().upgrading ? "border-primary/40" : "border-border"}`}
      testID={`computer-${card().bot}`}
    >
      <View class="flex-row items-center gap-2.5">
        <BotAvatar shape={card().avatarShape} color={card().avatarColor} size={32} />
        <View class="min-w-0 flex-1 gap-0.5">
          <Text class="text-[13px] font-medium text-foreground">{card().name}</Text>
          <View class="flex-row flex-wrap items-center gap-1.5">
            <View class={`size-1.5 rounded-full ${TONE_BG[card().tone] ?? "bg-muted-foreground"}`} />
            <Text class={`text-xs ${TONE_TEXT[card().tone] ?? "text-muted-foreground"}`}>{card().status}</Text>
            <Text class="text-xs text-muted-foreground">·</Text>
            <Text class="text-xs text-muted-foreground">{card().lastUsed}</Text>
            <Text class="text-xs text-muted-foreground">·</Text>
            <Text class="font-mono text-[11px] text-muted-foreground" tooltip={card().imageFull}>
              {card().image}
            </Text>
            <If when={card().latest}>
              {(latest) => <Text class="font-mono text-[11px] text-primary">{`↑ ${latest()}`}</Text>}
            </If>
          </View>
        </View>
        <If
          when={card().button}
          else={
            <View class="rounded-full bg-secondary px-2 py-0.5">
              <Text class="text-[11px] text-muted-foreground">{card().pill ?? ""}</Text>
            </View>
          }
        >
          {(label) => <Button label={label()} size="sm" disabled={props.busy} onPress={props.onUpgrade} />}
        </If>
      </View>
      <If when={card().upgrading}>{(text) => <Text class="text-xs text-muted-foreground">{text()}</Text>}</If>
      <View class="flex-row items-stretch gap-4">
        {card().meters.map((meter) => (
          <View class="min-w-0 flex-1 gap-1.5">
            <View class="flex-row justify-between gap-1">
              <Text class="text-[11.5px] text-muted-foreground">{meter.label}</Text>
              <Text class={`text-[11.5px] ${meter.percent === null ? "text-muted-foreground" : "text-foreground"}`}>
                {meter.value}
              </Text>
            </View>
            <Bar percent={meter.percent ?? 0} tone={meter.warning ? "warning" : "foreground"} height="h-1" />
          </View>
        ))}
      </View>
      {card().notices.map((notice) => (
        <Notice text={notice.text} tone={notice.tone} />
      ))}
    </View>
  );
}

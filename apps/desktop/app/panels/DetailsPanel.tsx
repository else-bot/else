// The details panel on the right (Primary+Shift+B), laid out as the GPUI
// panel: the Details and Computer tabs in its header beside Find and the
// panel toggle, the bot's avatar and name (Edit), then stacked sections
// split by hairlines: Usage, Model, Rules, Routines, Reminders, Watching
// and Triggers, with Delete bot at the foot. The model, the rules, a
// version and a routine open inside the panel, with Back. The state is
// Rust's (`Details`, `BotModel`, `BotRules`, `BotRoutines`).
import { type Accessor, effect, type JSX, Scroll, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton, Switch as BaseSwitch } from "nsh/base";
import { isAvailable, Menu } from "nsh/desktop";
import { BotAvatar, BotRoutines, type DetailsItem, type DetailsState, Details } from "else-native";
import { type Scope, useScope } from "else-native/scope";
import { detailsTab, showDetailsTab } from "../computer";
import { deleteBot, editBot, finding, setDetails, toggleFind } from "../store";
import { openUsageFor } from "../settings/sheet";
import { Button, IconButton } from "../ui/Button";
import { alertProblem, confirm } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { Segments } from "../ui/Segments";
import { Note, Problem, SectionLabel } from "../ui/Text";
import { modelRequest } from "../components/switchModel";
import { ComputerPanel } from "./ComputerTab";
import { ruleRequest } from "../components/viewRuleChange";
import { ModelView } from "./ModelView";
import { RoutineView } from "./RoutineView";
import { RulesView, VersionView } from "./RulesView";

/** What the panel shows: the details, or a page opened from them. */
export type PanelView =
  | { view: "details" }
  | { view: "model" }
  | { view: "rules" }
  | { view: "version"; version: number }
  | { view: "routine"; routine: string };

const EMPTY: DetailsState = {
  found: false,
  name: "",
  avatarShape: "",
  avatarColor: "",
  model: "Loading…",
  modelCard: { name: null, detail: "Loading…", warning: null },
  rules: "Loading…",
  rulesCard: { title: null, detail: "Loading…", fresh: false, historyOnly: false },
  rulesOpen: false,
  rulesFresh: 0,
  category: "",
  muted: false,
  muteBusy: false,
  muteNote: "",
  main: true,
  delete: { busy: false, problem: null },
  lists: "loading",
  listsProblem: null,
  stale: false,
  sections: [],
};

/** Opens `bot`'s details while the calling view lives, and reads what
 * `read` takes from them by its lease. */
export function useBot<S>(bot: string, read: (lease: number) => Promise<Accessor<S>>, empty: S): Scope<number, S> {
  return useScope(() => Details.open(bot), read, (lease) => Details.close(lease), empty);
}

export function DetailsPanel(props: { bot: string }) {
  const bot = props.bot;
  const stack = signal<PanelView[]>([{ view: "details" }]);
  const top = () => stack()[stack().length - 1];
  const push = (view: PanelView) => stack.update((views) => [...views, view]);
  const back = () => stack.update((views) => (views.length > 1 ? views.slice(0, -1) : views));
  const title = () => {
    const now = top();
    switch (now.view) {
      case "model":
        return "Model";
      case "rules":
        return "Rules";
      case "version":
        return `v${now.version}`;
      case "routine":
        return "Routine";
      default:
        return "Details";
    }
  };
  // "Switch model" in the transcript opens the Model view.
  effect(() => {
    const asked = modelRequest();
    if (asked?.bot === bot && untracked(() => top().view) !== "model") untracked(() => push({ view: "model" }));
  });
  // "View" on a rule change in the transcript opens that version.
  effect(() => {
    const asked = ruleRequest();
    if (asked?.bot === bot) untracked(() => push({ view: "version", version: asked.version }));
  });
  // Back on the details, the model and rules are read again.
  effect(() => {
    Details.shown(bot, top().view === "details").catch(() => {});
  });
  return (
    <View class="flex-1 border-l border-sidebar-border bg-sidebar">
      <If
        when={stack().length > 1}
        else={
          // The tabs are the panel's header, beside Find and the panel
          // toggle the conversation's header gives up while it shows.
          <View class="h-14 flex-row items-center gap-2 border-b border-sidebar-border pr-3 pl-4">
            <Segments
              label="Details or computer"
              value={detailsTab()}
              onChange={showDetailsTab}
              items={[
                { value: "details", label: "Details", testID: "details-tab" },
                { value: "computer", label: "Computer", testID: "computer-tab-button" },
              ]}
            />
            <View class="flex-1" />
            <IconButton icon="search" label="Find in conversation" shortcut="mod+f" selected={finding()} onPress={toggleFind} />
            <IconButton
              icon="panel-right"
              label="Close details"
              shortcut="mod+shift+b"
              selected
              onPress={() => setDetails(false)}
            />
          </View>
        }
      >
        <View class="h-14 flex-row items-center gap-1 border-b border-sidebar-border px-3">
          <IconButton icon="chevron-left" label="Back" onPress={back} />
          <Text role="header" class="flex-1 text-[13px] font-semibold text-sidebar-foreground">
            {title()}
          </Text>
          <IconButton icon="x" label="Close details" shortcut="mod+shift+b" onPress={() => setDetails(false)} />
        </View>
      </If>
      <View class="flex-1">
        {() => {
          const now = top();
          switch (now.view) {
            case "model":
              return <ModelView bot={bot} onSaved={back} />;
            case "rules":
              return <RulesView bot={bot} onVersion={(version) => push({ view: "version", version })} />;
            case "version":
              return <VersionView bot={bot} version={now.version} />;
            case "routine":
              return <RoutineView bot={bot} routine={now.routine} onGone={back} />;
            default:
              return <BotPane bot={bot} onOpen={push} computer={detailsTab() === "computer"} />;
          }
        }}
      </View>
    </View>
  );
}

/** Both tabs open on the bot itself, then the tab's body; the Details tab
 * ends with Delete bot. */
function BotPane(props: { bot: string; onOpen: (view: PanelView) => void; computer: boolean }) {
  const bot = props.bot;
  const scope = useBot(bot, (lease) => Details.state(lease), EMPTY);
  const state = (): DetailsState => {
    const problem = scope.failed();
    return problem === null ? scope.state() : { ...EMPTY, lists: "failed", listsProblem: problem };
  };
  return (
    <View class="flex-1">
      <Identity bot={bot} state={state()} />
      <If when={!props.computer} else={<ComputerPanel bot={bot} />}>
        <Scroll class="flex-1" contentClass="pt-2 pb-6">
          <Usage bot={bot} />
          <ModelSection state={state()} onOpen={() => props.onOpen({ view: "model" })} />
          <RulesSection state={state()} onOpen={() => props.onOpen({ view: "rules" })} />
          <Lists bot={bot} state={state()} onOpen={props.onOpen} />
        </Scroll>
        <If when={!state().main}>
          <View class="gap-1.5 border-t border-sidebar-border px-4 py-3">
            <BaseButton
              onPress={() => deleteBot(bot)}
              disabled={!state().found || state().delete.busy}
              accessibilityLabel="Delete bot"
              class={`h-8 flex-row items-center justify-center gap-2 rounded-(--radius) hover:bg-destructive/10 active:bg-destructive/15 disabled:opacity-45 ${
                state().delete.busy ? "" : "cursor-pointer"
              }`}
            >
              <Icon name="trash" tone="destructive" />
              <Text class="text-[13px] font-medium text-destructive">Delete bot</Text>
            </BaseButton>
            <If when={state().delete.problem}>{(problem) => <Problem text={problem()} />}</If>
          </View>
        </If>
      </If>
    </View>
  );
}

/** The bot's 32 px avatar and its name; a press on either edits them. */
function Identity(props: { bot: string; state: DetailsState }) {
  return (
    <View class="flex-row items-center gap-1 border-b border-sidebar-border px-4 py-3">
      <BaseButton
        onPress={() => editBot(props.bot)}
        disabled={!props.state.found}
        accessibilityLabel="Edit avatar"
        class="size-8 cursor-pointer items-center justify-center rounded-(--radius)"
      >
        <If when={props.state.found}>
          <BotAvatar shape={props.state.avatarShape} color={props.state.avatarColor} size={32} live />
        </If>
      </BaseButton>
      <BaseButton
        onPress={() => editBot(props.bot)}
        disabled={!props.state.found}
        accessibilityLabel={`${props.state.name}, rename`}
        testID="bot-name"
        class="min-w-0 shrink cursor-pointer flex-row items-center gap-1.5 rounded-(--radius) px-2 py-0.5 hover:bg-sidebar-accent"
      >
        <Text class="line-clamp-1 shrink text-[15px] leading-5 font-semibold text-sidebar-foreground">{props.state.name}</Text>
        <Icon name="pencil" tone="faint" size="xs" />
      </BaseButton>
    </View>
  );
}

/** A titled group of rows: a label, 16 px of padding and one full-width
 * rule under it, as the GPUI panel's `section`. */
function Section(props: { title: string; action?: JSX.Element; children?: JSX.Element }) {
  return (
    <View class="gap-3 border-b border-sidebar-border p-4">
      <View class="flex-row items-center">
        <View class="flex-1">
          <SectionLabel text={props.title} />
        </View>
        {props.action}
      </View>
      {props.children}
    </View>
  );
}

/** Usage: one button that opens Settings › Usage on this bot. */
function Usage(props: { bot: string }) {
  return (
    <Section
      title="Usage"
      action={
        <Button
          label="Open"
          accessibilityLabel="Open this bot's usage in Settings"
          testID="open-bot-usage"
          onPress={() => openUsageFor(props.bot)}
        />
      }
    />
  );
}

/** A row that opens something: its name over one meta line, a chevron. */
function OpenRow(props: {
  label: string;
  name: string | null;
  detail: string;
  dot?: boolean;
  enabled: boolean;
  onPress: () => void;
  testID?: string;
}) {
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={!props.enabled}
      accessibilityLabel={props.label}
      testID={props.testID}
      class={`-m-2 flex-row items-center gap-2 rounded-(--radius) p-2 ${props.enabled ? "cursor-pointer hover:bg-sidebar-accent" : ""}`}
    >
      <View class="flex-1 gap-0.5">
        <If when={props.name}>{(name) => <ItemName text={name()} />}</If>
        <View class="flex-row items-center gap-1.5">
          <If when={props.dot}>
            <View class="size-1.5 rounded-full bg-primary" />
          </If>
          <Text class="shrink text-[12.5px] leading-[18px] text-muted-foreground">{props.detail}</Text>
        </View>
      </View>
      <If when={props.enabled}>
        <Icon name="chevron-right" tone="muted" size="md" />
      </If>
    </BaseButton>
  );
}

function ModelSection(props: { state: DetailsState; onOpen: () => void }) {
  const card = () => props.state.modelCard;
  return (
    <Section title="Model">
      <View class="gap-1">
        <OpenRow
          label="Change model"
          name={card().name ?? null}
          detail={card().detail}
          enabled={props.state.found}
          onPress={props.onOpen}
          testID="change-model"
        />
        <If when={card().warning}>{(warning) => <Alert text={warning()} />}</If>
      </View>
    </Section>
  );
}

function RulesSection(props: { state: DetailsState; onOpen: () => void }) {
  const card = () => props.state.rulesCard;
  return (
    <Section
      title="Rules"
      action={
        <If when={card().historyOnly}>
          <Button label="Open" accessibilityLabel="Open rules" onPress={props.onOpen} />
        </If>
      }
    >
      <If when={card().title} else={<Note text={card().detail} />}>
        {(title) => (
          <OpenRow
            label="Open rules"
            name={title()}
            detail={card().detail}
            dot={card().fresh}
            enabled
            onPress={props.onOpen}
            testID="rules-summary"
          />
        )}
      </If>
    </Section>
  );
}

/** Routines, Reminders, Watching (only while something is watched) and
 * Triggers. */
function Lists(props: { bot: string; state: DetailsState; onOpen: (view: PanelView) => void }) {
  return (
    <View>
      {() => {
        const now = props.state;
        if (now.lists !== "ready") {
          return (
            <View class="p-4">
              {now.lists === "failed" ? <Problem text={now.listsProblem ?? ""} /> : <Note text="Loading…" />}
            </View>
          );
        }
        return (
          <View>
            <If when={now.stale}>
              <View class="px-4 pt-2">
                <Note text="Updating…" />
              </View>
            </If>
            {now.sections
              .filter((list) => list.title !== "Watching" || list.items.length > 0)
              .map((list) => (
                <Section title={list.title}>
                  {list.items.length === 0 ? (
                    <Note text={list.empty} />
                  ) : (
                    <View class="gap-3">
                      {list.items.map((item) => (
                        <Item bot={props.bot} item={item} onOpen={props.onOpen} />
                      ))}
                    </View>
                  )}
                </Section>
              ))}
          </View>
        );
      }}
    </View>
  );
}

function ItemName(props: { text: string }) {
  return <Text class="text-[14px] leading-5 font-medium text-sidebar-foreground">{props.text}</Text>;
}

/** A problem in a row, with a small warning icon. */
function Alert(props: { text: string }) {
  return (
    <View class="flex-row items-start gap-1.5 pt-0.5">
      <View class="pt-[3px]">
        <Icon name="triangle-alert" tone="destructive" size="xs" />
      </View>
      <Text class="flex-1 text-[12.5px] leading-[18px] text-destructive">{props.text}</Text>
    </View>
  );
}

/** An item of a list: its name over one meta line and a warning; beside
 * it, a routine's actions and switch, a trigger's delete and switch, or a
 * watcher's Stop. A press on a routine's name opens its page. */
function Item(props: { bot: string; item: DetailsItem; onOpen: (view: PanelView) => void }) {
  const item = () => props.item;
  // A trigger's change, while the server has not answered.
  const saving = signal(false);
  const run = (call: () => Promise<void>, title: string) => {
    saving.set(true);
    call()
      .catch(alertProblem(title))
      .finally(() => saving.set(false));
  };
  const flip = (on: boolean) => {
    const now = item();
    if (now.kind === "routine") {
      BotRoutines.setRoutine(props.bot, now.id, "enable", on).catch(alertProblem("Couldn't save"));
    } else if (now.trigger) {
      const kind = now.trigger.kind;
      run(() => Details.setTrigger(props.bot, kind, now.id, on), "Couldn't save");
    }
  };
  const busy = () => saving() || (item().switch?.busy ?? false);
  return (
    <View class="gap-0.5" testID={`details-item-${item().key}`}>
      <View class="flex-row items-start gap-2">
        <BaseButton
          onPress={() => item().kind === "routine" && props.onOpen({ view: "routine", routine: item().id })}
          disabled={item().kind !== "routine"}
          accessibilityLabel={item().title}
          class={`flex-1 gap-0.5 ${item().kind === "routine" ? "cursor-pointer" : ""}`}
        >
          <ItemName text={item().title} />
          <If when={item().meta.length > 0}>
            <Text class="text-xs leading-[18px] text-muted-foreground">{item().meta.join(" · ")}</Text>
          </If>
        </BaseButton>
        <View class="flex-row items-center gap-1">
          <If when={item().kind === "routine"}>
            <IconButton
              icon="ellipsis"
              size="sm"
              label={`Actions for ${item().title}`}
              disabled={busy()}
              onPress={() => routineMenu(props.bot, item())}
            />
          </If>
          <If when={item().trigger}>
            {(trigger) => (
              <IconButton
                icon="trash"
                size="sm"
                label={`Delete the trigger for ${item().title}`}
                disabled={busy()}
                onPress={async () => {
                  const now = item();
                  if (await confirm(`Delete ${now.sheetTitle}?`, trigger().deleteNote, "Delete")) {
                    run(() => Details.deleteTrigger(props.bot, trigger().kind, now.id), "Couldn't delete");
                  }
                }}
              />
            )}
          </If>
          <If when={item().kind === "watcher"}>
            <Button
              label={saving() ? "Stopping…" : "Stop"}
              size="sm"
              variant="ghost"
              accessibilityLabel={`${saving() ? "Stopping" : "Stop"} watching ${item().title}`}
              disabled={saving()}
              onPress={() => run(() => Details.stopWatcher(props.bot, item().id), "Couldn't stop")}
            />
          </If>
          <If when={item().switch}>
            {(now) => (
              <Toggle
                label={item().kind === "routine" ? `Run ${item().title}` : `Run the trigger for ${item().title}`}
                on={now().on}
                disabled={busy() || now().locked}
                onChange={flip}
              />
            )}
          </If>
        </View>
      </View>
      <If when={item().warning}>{(warning) => <Alert text={warning()} />}</If>
    </View>
  );
}

/** A switch without a label beside it; its name is for screen readers. */
function Toggle(props: { label: string; on: boolean; disabled: boolean; onChange: (on: boolean) => void }) {
  return (
    <BaseSwitch
      checked={props.on}
      disabled={props.disabled}
      onChange={({ checked }) => props.onChange(checked)}
      accessibilityLabel={props.label}
      class={`disabled:opacity-50 ${props.disabled ? "" : "cursor-pointer"}`}
      trackClass="h-[18px] w-8 rounded-full bg-switch-off p-0.5 transition-colors checked:bg-primary"
      thumbClass="size-3.5 rounded-full bg-thumb shadow-sm transition-transform checked:translate-x-3.5"
    />
  );
}

/** A routine's actions: whether it posts only news, and Delete; a
 * reminder has only Delete. */
async function routineMenu(bot: string, item: DetailsItem) {
  if (!isAvailable) return;
  const remove = async () => {
    const reminder = item.quiet === null;
    const note = reminder
      ? "The reminder leaves the list and its task won't run. A run already in progress finishes."
      : "The routine leaves the list and won't run again. A run already in progress finishes.";
    if (await confirm(`Delete ${item.title}?`, note, "Delete")) {
      await BotRoutines.deleteRoutine(bot, item.id).catch(alertProblem("Couldn't delete"));
    }
  };
  const quiet = item.quiet;
  await Menu.popup([
    ...(quiet === null
      ? []
      : [
          {
            label: "Quiet if no news",
            checked: quiet,
            onSelect: () =>
              BotRoutines.setRoutine(bot, item.id, "quiet", !quiet).catch(alertProblem("Couldn't save")),
          },
          { type: "separator" as const },
        ]),
    { label: "Delete…", onSelect: remove },
  ]);
}

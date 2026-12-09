// The details panel on the right (Primary+Shift+B): the bot's avatar and
// name (Edit), its model, rules, category and mute, its routines,
// reminders, what it watches and what wakes it, and Delete. The model, the
// rules, a version and a routine open inside the panel, with Back. The
// state is Rust's (`Details`, `BotModel`, `BotRules`, `BotRoutines`).
import { type Accessor, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { isAvailable, Menu } from "nsh/desktop";
import { BotAvatar, type DetailsItem, type DetailsState, Details } from "else-native";
import { type Scope, useScope } from "else-native/scope";
import { detailsTab, showDetailsTab } from "../computer";
import { deleteBot, editBot, moveToCategory, setDetails } from "../store";
import { Button, IconButton } from "../ui/Button";
import { alertProblem, confirm } from "../ui/Dialog";
import { Switch } from "../ui/Switch";
import { Segments } from "../ui/Segments";
import { Note, Problem } from "../ui/Text";
import { modelRequest } from "../components/switchModel";
import { ComputerPanel } from "./ComputerTab";
import { ruleRequest } from "../components/viewRuleChange";
import { ModelView } from "./ModelView";
import { RoutineView } from "./RoutineView";
import { RulesView, VersionView } from "./RulesView";
import { ActionRow, divided, Group, LinkRow } from "./Rows";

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
  rules: "Loading…",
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
      <View class="h-14 flex-row items-center gap-1 border-b border-sidebar-border px-3">
        <If when={stack().length > 1}>
          <IconButton icon="chevron-left" label="Back" onPress={back} />
        </If>
        <Text role="header" class="flex-1 text-[13px] font-semibold text-sidebar-foreground">
          {title()}
        </Text>
        <IconButton icon="x" label="Close details" shortcut="mod+shift+b" onPress={() => setDetails(false)} />
      </View>
      <If when={stack().length === 1}>
        <View class="border-b border-sidebar-border px-3 py-2">
          <Segments
            label="Details or computer"
            grow
            value={detailsTab()}
            onChange={showDetailsTab}
            items={[
              { value: "details", label: "Details", testID: "details-tab" },
              { value: "computer", label: "Computer", icon: "laptop", testID: "computer-tab-button" },
            ]}
          />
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
              return detailsTab() === "computer" ? <ComputerPanel bot={bot} /> : <DetailsView bot={bot} onOpen={push} />;
          }
        }}
      </View>
    </View>
  );
}

function DetailsView(props: { bot: string; onOpen: (view: PanelView) => void }) {
  const bot = props.bot;
  const scope = useBot(bot, (lease) => Details.state(lease), EMPTY);
  const state = (): DetailsState => {
    const problem = scope.failed();
    return problem === null ? scope.state() : { ...EMPTY, lists: "failed", listsProblem: problem };
  };
  return (
    <Scroll class="flex-1" contentClass="gap-5 p-4">
      <View class="items-center gap-2">
        <If when={state().found}>
          <BotAvatar shape={state().avatarShape} color={state().avatarColor} size={64} live />
        </If>
        <Text class="text-base font-semibold text-foreground">{state().name}</Text>
        <If when={state().found}>
          <Button label="Edit Name and Avatar" size="sm" icon="pencil" onPress={() => editBot(bot)} />
        </If>
      </View>
      <Group note="Rules are what the bot does whenever something happens. Ask it in the chat to add or change one.">
        <LinkRow title="Model" value={state().model} onPress={() => props.onOpen({ view: "model" })} />
        <View class="h-px bg-border" />
        <LinkRow
          title="Rules"
          value={rulesValue(state())}
          onPress={state().rulesOpen ? () => props.onOpen({ view: "rules" }) : null}
        />
      </Group>
      <Group note={state().muteNote}>
        <LinkRow title="Category" value={state().category} onPress={() => moveToCategory(bot)} />
        <View class="h-px bg-border" />
        <View class="px-3 py-2">
          <Switch
            label="Mute"
            checked={state().muted}
            disabled={state().muteBusy}
            onChange={(on) => Details.setMuted(bot, on).catch(alertProblem("Couldn't change the mute"))}
          />
        </View>
      </Group>
      <View>
        {() => {
          const now = state();
          if (now.lists !== "ready") {
            return now.lists === "failed" ? <Problem text={now.listsProblem ?? ""} /> : <Note text="Loading…" />;
          }
          return (
            <View class="gap-5">
              <If when={now.stale}>
                <Note text="Updating…" />
              </If>
              {now.sections.map((list) => (
                <Group title={list.title}>
                  {list.items.length === 0 ? (
                    <Text class="p-3 text-xs leading-[18px] text-muted-foreground">{list.empty}</Text>
                  ) : (
                    <View>{divided(list.items.map((item) => <Item bot={bot} item={item} onOpen={props.onOpen} />))}</View>
                  )}
                </Group>
              ))}
            </View>
          );
        }}
      </View>
      <If when={!state().main}>
        <View class="gap-1.5">
          <Group>
            <ActionRow
              title="Delete Bot…"
              destructive
              enabled={!state().delete.busy}
              onPress={() => deleteBot(bot)}
            />
          </Group>
          <If when={state().delete.problem}>{(problem) => <Problem text={problem()} />}</If>
        </View>
      </If>
    </Scroll>
  );
}

/** The Rules row's value: how many, and how many changed since the owner
 * last opened them, as the GPUI panel says it. */
function rulesValue(state: DetailsState): string {
  const fresh = state.rulesFresh;
  if (fresh === 0) return state.rules;
  return `${state.rules} · ${fresh} changed since you looked`;
}

/** An item of a list: its title, its detail lines (a warning one in the
 * warning color); a press opens a routine, or the actions on a watcher or
 * a trigger. */
function Item(props: { bot: string; item: DetailsItem; onOpen: (view: PanelView) => void }) {
  const item = props.item;
  return (
    <View
      role="button"
      accessibilityLabel={item.title}
      onPress={(e) => act(props.bot, item, props.onOpen, e.pagePosition)}
      class="cursor-pointer gap-0.5 px-3 py-2 hover:bg-hover"
    >
      <Text class="text-[13px] text-foreground">{item.title}</Text>
      {item.lines.map((line) => (
        <Text class="text-xs leading-[18px] text-muted-foreground">{line}</Text>
      ))}
      <If when={item.warning}>{(line) => <Text class="text-xs leading-[18px] text-warning">{line()}</Text>}</If>
      <If when={item.body}>
        {(body) => <Text class="line-clamp-3 text-xs leading-[18px] text-muted-foreground">{body()}</Text>}
      </If>
    </View>
  );
}

async function act(
  bot: string,
  item: DetailsItem,
  open: (view: PanelView) => void,
  at?: { x: number; y: number },
) {
  if (item.kind === "routine") {
    open({ view: "routine", routine: item.id });
    return;
  }
  if (!isAvailable) return;
  if (item.kind === "watcher") {
    await Menu.popup(
      [
        {
          label: "Stop Watching",
          onSelect: () => Details.stopWatcher(bot, item.id).catch(alertProblem("Couldn't save")),
        },
      ],
      at,
    );
    return;
  }
  const trigger = item.trigger;
  if (!trigger) return;
  await Menu.popup(
    [
      {
        label: trigger.on ? "Turn Off" : "Turn On",
        onSelect: () =>
          Details.setTrigger(bot, trigger.kind, item.id, !trigger.on).catch(alertProblem("Couldn't save")),
      },
      { type: "separator" },
      {
        label: `${trigger.deleteLabel}…`,
        onSelect: async () => {
          if (await confirm(`Delete ${item.sheetTitle}?`, trigger.deleteNote, "Delete")) {
            await Details.deleteTrigger(bot, trigger.kind, item.id).catch(alertProblem("Couldn't save"));
          }
        },
      },
    ],
    at,
  );
}

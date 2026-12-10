// A bot's details, as the desktop's right panel shows them: its avatar and
// name, its model, rules, category and mute, its routines, reminders, what
// it is watching and what wakes it, and Delete. The lists come from the
// bot's open chat, so they follow its live updates. The state is Rust's
// (`else-native`'s `Details`); this page shows it and calls its actions.
import { type Accessor, effect, Scroll, Text, View } from "nsh";
import { AlertDialog, Button, NavPage } from "nsh/base";
import { BotAvatar, type DetailsItem, type DetailsList, type DetailsState, Details } from "else-native";
import { ActionRow, Card, Footnote, LinkRow, Section, Separator, SwitchRow } from "../components/Grouped";
import { message, type Scope, useScope } from "else-native/scope";
import { nav, type Route } from "../nav";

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

/** Opens `bot`'s details (and its chat, for the lists) while the calling
 * page lives, and reads what `read` takes from them by the page's lease:
 * the details, its rules or a routine. */
export function useBot<S>(bot: string, read: (lease: number) => Promise<Accessor<S>>, empty: S): Scope<number, S> {
  return useScope(
    () => Details.open(bot),
    read,
    (lease) => Details.close(lease),
    empty,
  );
}

/** `bot`'s details, live, while the calling page lives. */
export function useDetails(bot: string): Accessor<DetailsState> {
  const details = useBot(bot, (lease) => Details.state(lease), EMPTY);
  return () => {
    const problem = details.failed();
    return problem === null ? details.state() : { ...EMPTY, lists: "failed", listsProblem: problem };
  };
}

/** Closes every page of `bot`, as deleting it does. */
export function closeBot(bot: string) {
  const routes = nav().routes();
  nav().setRoutes(routes.filter((route) => !("bot" in route) || route.bot !== bot));
}

export function DetailsPage(props: { bot: string }) {
  const bot = props.bot;
  const state = useDetails(bot);
  // Back on top of the stack (from the Model or Rules page, or after
  // another device changed something), the model and rules are read again.
  effect(() => {
    const routes = nav().routes();
    const top: Route | undefined = routes[routes.length - 1];
    const shown = top?.name === "details" && top.bot === bot;
    Details.shown(bot, shown).catch(() => {});
  });
  return (
    <NavPage
      title="Details"
      headerLargeTitle={false}
      ios={{
        headerRightItems: state().found
          ? [{ key: "edit", label: "Edit", onPress: () => nav().push({ name: "edit-bot", bot }) }]
          : [],
      }}
    >
      <Scroll class="flex-1 bg-background">
        <View class="gap-6 py-6">
          <View class="items-center gap-2 pb-2">
            <If when={state().found}>
              <BotAvatar shape={state().avatarShape} color={state().avatarColor} size={96} />
            </If>
            <Text class="text-[22px] font-bold text-foreground">{state().name}</Text>
          </View>
          <View>
            <Card>
              <LinkRow title="Model" value={state().model} onPress={() => nav().push({ name: "model", bot })} />
              <Separator />
              <LinkRow
                title="Rules"
                value={state().rules}
                onPress={state().rulesOpen ? () => nav().push({ name: "rules", bot }) : null}
              />
            </Card>
            <Footnote>
              Rules are what the bot does whenever something happens. Ask it in the chat to add or change one.
            </Footnote>
          </View>
          <View>
            <Card>
              <LinkRow
                title="Category"
                value={state().category}
                onPress={() => nav().push({ name: "category-picker", bot })}
              />
              <Separator />
              <SwitchRow
                title="Mute"
                checked={state().muted}
                enabled={!state().muteBusy}
                onChange={(on) => Details.setMuted(bot, on).catch(() => {})}
              />
            </Card>
            <Footnote>{state().muteNote}</Footnote>
          </View>
          <Lists bot={bot} state={state()} />
          <If when={!state().main}>
            <View>
              <Card>
                <ActionRow
                  title="Delete Bot"
                  destructive
                  enabled={!state().delete.busy}
                  onPress={() => confirmDelete(bot, state().name)}
                />
              </Card>
              <If when={state().delete.problem}>{(problem) => <Footnote>{problem()}</Footnote>}</If>
            </View>
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

function Lists(props: { bot: string; state: DetailsState }) {
  return (
    <View>
      {() => {
        const state = props.state;
        if (state.lists !== "ready") {
          return <Footnote>{state.lists === "failed" ? (state.listsProblem ?? "") : "Loading…"}</Footnote>;
        }
        return (
          <View class="gap-6">
            <If when={state.stale}>
              <Footnote>Updating…</Footnote>
            </If>
            {state.sections.map((list) => (
              <ListSection bot={props.bot} list={list} />
            ))}
          </View>
        );
      }}
    </View>
  );
}

/** One list: its title, then its items or what to ask the bot when it is empty. */
function ListSection(props: { bot: string; list: DetailsList }) {
  return (
    <Section title={props.list.title}>
      {props.list.items.length === 0 ? (
        <Text class="p-4 text-[15px] leading-5 text-muted-foreground">{props.list.empty}</Text>
      ) : (
        <View>
          {props.list.items.flatMap((item, i) => {
            const row = <Item bot={props.bot} item={item} />;
            return i === 0 ? [row] : [<Separator />, row];
          })}
        </View>
      )}
    </Section>
  );
}

/** An item of a list: a title, then detail lines, a warning one in orange;
 * a tap opens the owner's actions on it. */
function Item(props: { bot: string; item: DetailsItem }) {
  const item = props.item;
  return (
    <Button
      onPress={() => act(props.bot, item)}
      class="gap-0.5 px-4 py-[11px] active:bg-muted"
    >
      <Text class="text-[17px] text-foreground">{item.title}</Text>
      {item.lines.map((line) => (
        <Text class="text-[15px] leading-5 text-muted-foreground">{line}</Text>
      ))}
      <If when={item.warning}>{(line) => <Text class="text-[15px] leading-5 text-warning">{line()}</Text>}</If>
      <If when={item.body}>
        {(body) => <Text class="line-clamp-3 text-[15px] leading-5 text-muted-foreground">{body()}</Text>}
      </If>
    </Button>
  );
}

/** Opens a routine's page, or the action sheet of what watches or wakes the
 * bot: stop a watcher; turn a trigger off or on, or delete it. */
async function act(bot: string, item: DetailsItem) {
  if (item.kind === "routine") {
    nav().push({ name: "routine", bot, routine: item.id });
    return;
  }
  if (item.kind === "watcher") {
    const { action } = await AlertDialog.show({
      title: item.sheetTitle,
      presentation: "actionSheet",
      actions: [
        { id: "stop", label: "Stop Watching", role: "destructive" },
        { id: "cancel", label: "Cancel", role: "cancel" },
      ],
    });
    if (action === "stop") await Details.stopWatcher(bot, item.id).catch(couldntSave);
    return;
  }
  const trigger = item.trigger;
  if (!trigger) return;
  const { action } = await AlertDialog.show({
    title: item.sheetTitle,
    presentation: "actionSheet",
    actions: [
      trigger.on ? { id: "off", label: "Turn Off" } : { id: "on", label: "Turn On" },
      { id: "delete", label: trigger.deleteLabel, role: "destructive" },
      { id: "cancel", label: "Cancel", role: "cancel" },
    ],
  });
  if (action === "on" || action === "off") {
    await Details.setTrigger(bot, trigger.kind, item.id, action === "on").catch(couldntSave);
  }
  if (action === "delete") {
    const { action: confirmed } = await AlertDialog.show({
      title: `Delete ${item.sheetTitle}?`,
      description: trigger.deleteNote,
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "delete", label: "Delete", role: "destructive" },
      ],
    });
    if (confirmed === "delete") await Details.deleteTrigger(bot, trigger.kind, item.id).catch(couldntSave);
  }
}

function couldntSave(error: unknown) {
  AlertDialog.show({
    title: "Couldn't save",
    description: message(error),
    actions: [{ id: "ok", label: "OK", role: "cancel" }],
  });
}

/** Deletes the bot after a confirmation; its pages close with it. */
async function confirmDelete(bot: string, name: string) {
  if (!name) return;
  const { action } = await AlertDialog.show({
    title: `Delete ${name}?`,
    description: "Any work in progress stops and the bot leaves your list. Its history, memory and files are kept.",
    actions: [
      { id: "cancel", label: "Cancel", role: "cancel" },
      { id: "delete", label: "Delete", role: "destructive" },
    ],
  });
  if (action !== "delete") return;
  if (await Details.deleteBot(bot).catch(() => false)) closeBot(bot);
}

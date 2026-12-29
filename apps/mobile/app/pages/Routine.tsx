// One routine or reminder, opened from the bot's details: when it runs, its
// task, its recent runs, and the owner's controls, as the desktop's panel has
// them: on or off, quiet runs, retrying a failure or clearing it, and
// deleting. It shows the routine from the open chat, so it follows live
// updates.
import { effect, Scroll, Text, View } from "nsh";
import { AlertDialog, NavPage } from "nsh/base";
import { BotRoutines, type RoutineState, type RoutineView } from "else-native";
import { ActionRow, Card, Footnote, Problem, Section, separated, Separator, SwitchRow } from "../components/Grouped";
import { nav } from "../nav";
import { useBot } from "./Details";

const NONE: RoutineState = {
  title: "Routine",
  presence: "missing",
  missing: "",
  routine: null,
  request: { busy: false, problem: null },
};

export function Routine(props: { bot: string; routine: string }) {
  const { bot, routine } = props;
  const route = { name: "routine", bot, routine } as const;
  const leave = () => nav().remove(nav().routes().find((r) => r.name === "routine" && r.routine === routine) ?? route);
  const state = useBot(bot, (lease) => BotRoutines.routine(lease, routine), NONE).state;
  // Gone from the loaded lists (deleted elsewhere, or run once): the page
  // closes.
  effect(() => {
    if (state().presence === "gone") leave();
  });
  const idle = () => !state().request.busy;
  const remove = async (deleteNote: string) => {
    const { title } = state();
    const { action } = await AlertDialog.show({
      title: `Delete ${title}?`,
      description: deleteNote,
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "delete", label: "Delete", role: "destructive" },
      ],
    });
    if (action === "delete" && (await BotRoutines.deleteRoutine(bot, routine).catch(() => false))) leave();
  };
  return (
    <NavPage title={state().title} headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="gap-4 py-6">
          <If when={state().request.problem}>{(problem) => <Footnote>{problem()}</Footnote>}</If>
          <If when={state().routine} else={<Footnote>{state().missing}</Footnote>}>
            {(shown) => <Shown bot={bot} routine={routine} view={shown()} idle={idle()} onDelete={remove} />}
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

/** The routine on the lists: when it runs, its task, its recent runs and its
 * controls. */
function Shown(props: {
  bot: string;
  routine: string;
  view: RoutineView;
  idle: boolean;
  onDelete: (deleteNote: string) => void;
}) {
  const { bot, routine } = props;
  const view = () => props.view;
  return (
    <View class="gap-6">
      <Section title={view().whenTitle} footer={view().last}>
        <View>
          {() =>
            separated(view().when.map((line) => <Text class="px-4 py-[11px] text-[17px] text-foreground">{line}</Text>))
          }
        </View>
      </Section>
      <Section title="Task">
        <Text class="select-text px-4 py-[11px] text-[15px] leading-5 text-foreground">{view().task}</Text>
      </Section>
      <If when={view().runsProblem}>{(problem) => <Problem text={problem()} />}</If>
      <If when={view().runs.length > 0}>
        <Section title="Recent runs">
          <View>
            {() =>
              separated(
                view().runs.map((line) => (
                  <Text class="px-4 py-[11px] text-[15px] leading-5 text-muted-foreground">{line}</Text>
                )),
              )
            }
          </View>
        </Section>
      </If>
      <View>
        <Card>
          <SwitchRow
            title="On"
            checked={view().enabled}
            enabled={props.idle}
            onChange={(on) => BotRoutines.setRoutine(bot, routine, "enable", on)}
          />
          <If when={!view().reminder}>
            <Separator />
            <SwitchRow
              title="Only Post News"
              checked={view().quiet}
              enabled={props.idle}
              onChange={(on) => BotRoutines.setRoutine(bot, routine, "quiet", on)}
            />
          </If>
        </Card>
        <Footnote>{view().note}</Footnote>
      </View>
      <If when={view().canRetry || view().failed}>
        <Card>
          <If when={view().canRetry}>
            <ActionRow
              title={view().retryLabel}
              enabled={props.idle && !view().retrying}
              onPress={() => BotRoutines.retryRoutine(bot, routine)}
            />
          </If>
          <If when={view().canRetry && view().failed}>
            <Separator />
          </If>
          <If when={view().failed}>
            <ActionRow
              title="Clear Failures"
              enabled={props.idle}
              onPress={() => BotRoutines.clearFailures(bot, routine, view().failureRevision)}
            />
          </If>
        </Card>
      </If>
      <Card>
        <ActionRow
          title={view().deleteLabel}
          destructive
          enabled={props.idle}
          onPress={() => props.onDelete(view().deleteNote)}
        />
      </Card>
    </View>
  );
}

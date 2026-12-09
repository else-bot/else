// One routine or reminder, opened from the bot's details: when it runs, its
// task, and the owner's controls, as the desktop's panel has them: on or
// off, quiet runs, retrying a failure or clearing it, and deleting. It shows
// the routine from the open chat, so it follows live updates.
import { effect, Scroll, Text, View } from "nsh";
import { AlertDialog, NavPage } from "nsh/base";
import { BotRoutines, type RoutineState } from "else-native";
import { ActionRow, Card, Footnote, Section, separated, Separator, SwitchRow } from "../components/List";
import { follow } from "../follow";
import { nav } from "../nav";
import { openDetails } from "./Details";

const NONE: RoutineState = {
  found: false,
  gone: false,
  missing: "",
  title: "Routine",
  reminder: false,
  whenTitle: "",
  when: [],
  last: null,
  task: "",
  enabled: false,
  quiet: false,
  note: "",
  canRetry: false,
  retryLabel: "",
  retrying: false,
  failed: false,
  failureRevision: 0,
  deleteLabel: "",
  deleteNote: "",
  busy: false,
  problem: null,
};

export function Routine(props: { bot: string; routine: string }) {
  const { bot, routine } = props;
  const route = { name: "routine", bot, routine } as const;
  const leave = () => nav().remove(nav().routes().find((r) => r.name === "routine" && r.routine === routine) ?? route);
  const state = follow(
    openDetails(bot).then(() => BotRoutines.routine(bot, routine)),
    NONE,
    () => NONE,
  );
  // Gone from the loaded lists (deleted elsewhere, or run once): the page
  // closes.
  effect(() => {
    if (state().gone) leave();
  });
  const idle = () => !state().busy;
  const remove = async () => {
    const { title, deleteNote } = state();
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
          <If when={state().problem}>{(problem) => <Footnote>{problem()}</Footnote>}</If>
          <If when={state().found} else={<Footnote>{state().missing}</Footnote>}>
            <View class="gap-6">
              <Section title={state().whenTitle} footer={state().last}>
                <View>
                  {() =>
                    separated(
                      state().when.map((line) => <Text class="px-4 py-[11px] text-[17px] text-foreground">{line}</Text>),
                    )
                  }
                </View>
              </Section>
              <Section title="Task">
                <Text class="select-text px-4 py-[11px] text-[15px] leading-5 text-foreground">{state().task}</Text>
              </Section>
              <View>
                <Card>
                  <SwitchRow
                    title="On"
                    checked={state().enabled}
                    enabled={idle()}
                    onChange={(on) => BotRoutines.setRoutine(bot, routine, "enable", on)}
                  />
                  <If when={!state().reminder}>
                    <Separator />
                    <SwitchRow
                      title="Only Post News"
                      checked={state().quiet}
                      enabled={idle()}
                      onChange={(on) => BotRoutines.setRoutine(bot, routine, "quiet", on)}
                    />
                  </If>
                </Card>
                <Footnote>{state().note}</Footnote>
              </View>
              <If when={state().canRetry || state().failed}>
                <Card>
                  <If when={state().canRetry}>
                    <ActionRow
                      title={state().retryLabel}
                      enabled={idle() && !state().retrying}
                      onPress={() => BotRoutines.retryRoutine(bot, routine)}
                    />
                  </If>
                  <If when={state().canRetry && state().failed}>
                    <Separator />
                  </If>
                  <If when={state().failed}>
                    <ActionRow
                      title="Clear Failures"
                      enabled={idle()}
                      onPress={() => BotRoutines.clearFailures(bot, routine, state().failureRevision)}
                    />
                  </If>
                </Card>
              </If>
              <Card>
                <ActionRow title={state().deleteLabel} destructive enabled={idle()} onPress={remove} />
              </Card>
            </View>
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

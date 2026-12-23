// One routine or reminder: when it runs, its task, its switches, Retry
// Now, Clear Failures and Delete; its check and recent runs (`BotRoutines`).
import { effect, Scroll, Text, untracked, View } from "nsh";
import { BotRoutines, Details, type RoutineState } from "else-native";
import { Button } from "../ui/Button";
import { alertProblem, confirm } from "../ui/Dialog";
import { Switch } from "../ui/Switch";
import { Note, Problem } from "../ui/Text";
import { useBot } from "./useBot";
import { divided, Group } from "./Rows";

const NONE: RoutineState = {
  title: "Routine",
  presence: "missing",
  missing: "",
  routine: null,
  request: { busy: false, problem: null },
};

export function RoutineView(props: {
  bot: string;
  routine: string;
  onGone: () => void;
  onOpen: (view: { view: "routine-model"; routine: string }) => void;
}) {
  const { bot, routine } = props;
  const state = useBot(bot, (lease) => BotRoutines.routine(lease, routine), NONE).state;
  effect(() => {
    if (state().presence === "gone") untracked(props.onGone);
  });
  const idle = () => !state().request.busy;
  const remove = async (note: string) => {
    if (!(await confirm(`Delete ${state().title}?`, note, "Delete"))) return;
    if (await BotRoutines.deleteRoutine(bot, routine).catch(() => false)) props.onGone();
  };
  return (
    <Scroll class="flex-1" contentClass="gap-5 p-4">
      <Text class="text-base font-semibold text-foreground">{state().title}</Text>
      <If when={state().request.problem}>{(problem) => <Problem text={problem()} />}</If>
      <If when={state().routine} else={<Note text={state().missing} />}>
        {(view) => (
          <View class="gap-5">
            <Group title={view().whenTitle} note={view().last}>
              <View>
                {divided(view().when.map((line) => <Text class="px-3 py-2 text-[13px] text-foreground">{line}</Text>))}
              </View>
            </Group>
            <Group title="Task">
              <Text class="select-text px-3 py-2 text-xs leading-[18px] text-foreground">
                {view().task}
              </Text>
            </Group>
            <If when={view().check}>
              {(check) => (
                <Group title="Check" note={view().checkSecrets}>
                  <Text class="select-text px-3 py-2 font-mono text-xs leading-[18px] text-foreground">{check()}</Text>
                </Group>
              )}
            </If>
            <If when={view().runsProblem}>{(problem) => <Problem text={problem()} />}</If>
            <If when={view().runs.length > 0}>
              <Group title="Recent runs">
                <View>
                  {divided(
                    view().runs.map((line) => <Text class="px-3 py-2 text-xs text-muted-foreground">{line}</Text>),
                  )}
                </View>
              </Group>
            </If>
            <Group note={view().note}>
              <View class="px-3 py-2">
                <Switch
                  label="On"
                  checked={view().enabled}
                  disabled={!idle()}
                  onChange={(on) =>
                    BotRoutines.setRoutine(bot, routine, "enable", on).catch(alertProblem("Couldn't save"))
                  }
                />
              </View>
              <If when={!view().reminder}>
                <View class="h-px bg-border" />
                <View class="px-3 py-2">
                  <Switch
                    label="Only Post News"
                    checked={view().quiet}
                    disabled={!idle()}
                    onChange={(on) =>
                      BotRoutines.setRoutine(bot, routine, "quiet", on).catch(alertProblem("Couldn't save"))
                    }
                  />
                </View>
              </If>
            </Group>
            <If when={view().modelBadge}>
              {(badge) => (
                <Group title="Run with">
                  <View class="flex-row items-center gap-2 px-3 py-2">
                    <View class="rounded-sm bg-foreground/7 px-1.5 py-px">
                      <Text class="text-[11px] font-medium text-muted-foreground">{badge()}</Text>
                    </View>
                    <View class="flex-1" />
                    <Button
                      label="Change model…"
                      size="sm"
                      disabled={!idle()}
                      onPress={() => props.onOpen({ view: "routine-model", routine })}
                    />
                  </View>
                </Group>
              )}
            </If>
            <View class="flex-row flex-wrap gap-2">
              <If when={view().canRetry}>
                <Button
                  label={view().retryLabel}
                  disabled={!idle() || view().retrying}
                  onPress={() => BotRoutines.retryRoutine(bot, routine).catch(alertProblem("Couldn't retry"))}
                />
              </If>
              <If when={view().failed}>
                <Button
                  label="Clear Failures"
                  disabled={!idle()}
                  onPress={() =>
                    BotRoutines.clearFailures(bot, routine, view().failureRevision).catch(alertProblem("Couldn't save"))
                  }
                />
              </If>
              <Button
                label={`${view().deleteLabel}…`}
                variant="quiet-destructive"
                disabled={!idle()}
                onPress={async () => remove(await Details.deleteConfirmation(view().reminder ? "reminder" : "routine", 0))}
              />
            </View>
          </View>
        )}
      </If>
    </Scroll>
  );
}

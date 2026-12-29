// The bot's provider, model, reasoning and speed, each a pick-one list,
// and Save (`BotModel`).
import { Scroll, Text, View } from "nsh";
import { alertProblem } from "../ui/Dialog";
import { BotModel, type ModelState, type OptionItem, type PickList } from "else-native";
import { useScope } from "else-native/scope";
import { Button } from "../ui/Button";
import { Switch } from "../ui/Switch";
import { Note, Problem } from "../ui/Text";
import { divided, Group, OptionRow } from "./Rows";

const LOADING: ModelState = {
  status: "loading",
  problem: null,
  empty: null,
  goneNote: null,
  followsNote: null,
  lists: { providers: [], models: [], efforts: [], speeds: [] },
  saveLabel: "Save",
  canSave: false,
  saveProblem: null,
  refreshNote: null,
  unavailable: null,
  title: null,
  follow: null,
  followDetail: null,
  appliesNote: null,
};

/** The bot's model, or with `routine` that routine's: its own model, or
 * "Use bot model", as the GPUI app's Routine model dialog. */
export function ModelView(props: { bot: string; routine?: string; onSaved: () => void }) {
  const picker = useScope(
    () => (props.routine ? BotModel.openRoutine(props.bot, props.routine) : BotModel.open(props.bot)),
    (lease) => BotModel.state(lease),
    (lease) => BotModel.close(lease),
    LOADING,
  );
  const state = (): ModelState => {
    const problem = picker.failed();
    return problem === null ? picker.state() : { ...LOADING, status: "failed", problem };
  };
  const save = async () => {
    const lease = picker.handle();
    if (lease !== null && (await BotModel.save(lease).catch(() => false))) props.onSaved();
  };
  const options = (list: PickList, items: OptionItem[]) =>
    divided(
      items.map((item) => (
        <OptionRow
          label={item.label}
          detail={item.detail}
          picked={item.picked}
          enabled={item.enabled}
          fresh={item.fresh}
          onRecheck={
            list === "provider"
              ? async () => {
                  const lease = picker.handle();
                  if (lease !== null) await BotModel.recheck(lease, item.id).catch(alertProblem("Couldn't check it"));
                }
              : undefined
          }
          onPress={() => picker.act((lease) => BotModel.pick(lease, list, item.id))}
        />
      )),
    );
  return (
    <View class="flex-1">
      <Scroll class="flex-1" contentClass="gap-5 p-4">
        {() => {
          const now = state();
          if (now.status === "loading") return <Note text="Loading…" />;
          if (now.status === "failed") return <Problem text={now.problem ?? ""} />;
          if (now.empty) return <Note text={now.empty} />;
          const lists = now.follow !== true;
          return (
            <View class="gap-5">
              <If when={now.title}>{(title) => <Text class="line-clamp-1 text-sm text-foreground">{title()}</Text>}</If>
              <If when={now.follow !== null}>
                <View class="gap-1">
                  <Switch
                    label="Use bot model"
                    checked={now.follow === true}
                    onChange={(on) => picker.act((lease) => BotModel.followBot(lease, on).catch(alertProblem("Couldn't change it")))}
                  />
                  <If when={now.followDetail}>{(detail) => <Note text={detail()} />}</If>
                </View>
              </If>
              <If when={lists}>
              <If when={now.goneNote}>{(note) => <Note text={note()} />}</If>
              <Group title="Provider">
                <View>{options("provider", now.lists.providers)}</View>
              </Group>
              <If when={now.lists.models.length > 0}>
                <Group title="Model">
                  <View>{options("model", now.lists.models)}</View>
                </Group>
                <Group title="Reasoning">
                  <View>{options("effort", now.lists.efforts)}</View>
                </Group>
              </If>
              <If when={now.refreshNote}>{(note) => <Note text={note()} />}</If>
              <If when={now.lists.speeds.length > 0}>
                <Group title="Speed">
                  <View>{options("speed", now.lists.speeds)}</View>
                </Group>
              </If>
              </If>
              <If when={now.followsNote}>{(note) => <Note text={note()} />}</If>
              <If when={now.appliesNote}>{(note) => <Note text={note()} />}</If>
              <If when={now.unavailable}>{(note) => <Problem text={note()} />}</If>
            </View>
          );
        }}
      </Scroll>
      <View class="flex-row items-center gap-2 border-t border-sidebar-border px-4 py-3">
        <View class="flex-1">
          <If when={state().saveProblem}>{(problem) => <Text class="text-xs text-destructive">{problem()}</Text>}</If>
        </View>
        <Button label={state().saveLabel} variant="primary" disabled={!state().canSave} onPress={save} />
      </View>
    </View>
  );
}

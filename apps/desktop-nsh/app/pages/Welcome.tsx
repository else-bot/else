// The first-bot step a new installation shows before the shell, as the
// GPUI app's "Welcome to else.bot" card: name the main assistant and choose
// how it thinks. The step and its request are Rust's (`else-native`'s
// `WelcomeStep`); once the server takes it, the main bot opens.
import { effect, type JSX, Scroll, Text, View } from "nsh";
import { type OptionItem, type PickList, WelcomeStep, type WelcomeState } from "else-native";
import { useScope } from "else-native/scope";
import { select } from "../store";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import { divided, Group, OptionRow } from "../panels/Rows";

const LOADING: WelcomeState = {
  status: "loading",
  problem: null,
  name: "",
  lists: { providers: [], models: [], efforts: [], speeds: [] },
  unavailable: null,
  action: "Get started",
  busy: false,
  requestProblem: null,
  done: null,
};

/** The welcome card while the installation needs it, else `children`. */
export function Welcome(props: { children: () => JSX.Element }) {
  const step = useScope(
    () => WelcomeStep.open(),
    (id) => WelcomeStep.state(id),
    (id) => WelcomeStep.close(id),
    LOADING,
  );
  effect(() => {
    const main = step.state().done;
    if (main) select(main);
  });
  // A step that cannot be read leaves the shell, as the GPUI app does.
  const required = () => step.failed() === null && step.state().status === "required";
  return (
    <If when={required()} else={props.children()}>
      <Card state={step.state()} act={step.act} />
    </If>
  );
}

function Card(props: { state: WelcomeState; act: (act: (id: number) => unknown) => void }) {
  const submit = () => props.act((id) => WelcomeStep.submit(id));
  const options = (list: PickList, items: OptionItem[]) =>
    divided(
      items.map((item) => (
        <OptionRow
          label={item.label}
          detail={item.detail}
          picked={item.picked}
          enabled={item.enabled}
          onPress={() => props.act((id) => WelcomeStep.pick(id, list, item.id))}
        />
      )),
    );
  return (
    <View class="flex-1 items-center justify-center bg-muted p-6">
      <View class="max-h-full w-[640px] max-w-full gap-4 rounded-(--radius-lg) border border-border bg-background p-6">
        <Text role="header" class="text-xl text-foreground">
          Welcome to else.bot
        </Text>
        <Text class="text-sm text-muted-foreground">
          Your main assistant is your entry point: it knows you, remembers what matters, and hands work to other bots.
          Name it and choose how it thinks. New bots start with the same choice, and each bot can have its own.
        </Text>
        <Field
          label="Name"
          value={props.state.name}
          placeholder="Your assistant's name, e.g. Jarvis"
          autoFocus
          onChange={(name) => props.act((id) => WelcomeStep.setName(id, name))}
          onSubmit={submit}
        />
        <Scroll class="min-h-0 shrink" contentClass="gap-4">
          <Group title="Provider">
            <View>{options("provider", props.state.lists.providers)}</View>
          </Group>
          <If when={props.state.lists.models.length > 0}>
            <Group title="Model">
              <View>{options("model", props.state.lists.models)}</View>
            </Group>
            <Group title="Reasoning">
              <View>{options("effort", props.state.lists.efforts)}</View>
            </Group>
          </If>
          <If when={props.state.lists.speeds.length > 0}>
            <Group title="Speed">
              <View>{options("speed", props.state.lists.speeds)}</View>
            </Group>
          </If>
        </Scroll>
        <If when={props.state.unavailable}>
          {(why) => (
            <View class="flex-row items-center gap-2">
              <Text class="flex-1 text-sm text-muted-foreground">{why()}</Text>
              <Button label="Check again" size="sm" onPress={() => props.act((id) => WelcomeStep.reload(id))} />
            </View>
          )}
        </If>
        <If when={props.state.requestProblem}>{(why) => <Text class="text-sm text-destructive">{why()}</Text>}</If>
        <View class="flex-row justify-end">
          <Button
            label={props.state.action}
            variant="primary"
            disabled={props.state.busy || props.state.unavailable !== null}
            onPress={submit}
          />
        </View>
      </View>
    </View>
  );
}

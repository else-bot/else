// New Bot and Edit Bot: a bot's name, its avatar's shape and color, and for
// a new bot its provider and model. Each is presented as a page sheet over
// the stack with its own small stack (the model picker pushes inside it),
// Cancel at the top left and a swipe down that closes it. With unsaved
// changes, Cancel and the swipe ask before discarding them; while the form
// saves, the sheet stays, so the server's answer always finds it. The form
// is Rust's (`else-native`'s `BotForms`).
import { type Accessor, effect, type JSX, Scroll, signal, untracked, View } from "nsh";
import { AlertDialog, Button, createNavStack, Dialog, NavPage, NavStack } from "nsh/base";
import { Haptics } from "nsh/mobile";
import { type AvatarChoice, BotAvatar, type BotFormState, BotForms, type OptionItem, type PickList, type ProfileLists } from "else-native";
import { bots } from "else-native/session";
import { type Form, message, useScope } from "else-native/scope";
import { Group, LinkRow, NameField, OptionRow, Problem, Section, separated } from "../components/Grouped";
import { closeSheet, nav, sheet, type SheetRoute } from "../nav";

const EMPTY: BotFormState = {
  name: "",
  shape: "",
  color: "",
  action: "",
  ready: false,
  locked: false,
  closing: "clean",
  problem: null,
  shapes: [],
  colors: [],
  model: null,
  categories: [],
  done: null,
};

/** The sheet over the stack, while one is presented. */
export function FormSheet() {
  return <View>{() => sheet() && <Presented route={sheet()!} />}</View>;
}

type SheetPage = "form" | "model";

function Presented(props: { route: SheetRoute }) {
  const route = props.route;
  const form = useScope(
    () => (route.name === "new-bot" ? BotForms.openNew() : BotForms.openEdit(route.bot)),
    (id) => BotForms.state(id),
    (id) => BotForms.close(id),
    EMPTY,
  );
  const pages = createNavStack<SheetPage>(["form"]);
  const closing = () => form.state().closing;
  // The same presentation only: another may have replaced it.
  const close = () => {
    if (untracked(sheet) === route) closeSheet();
  };
  // The server took the form: the sheet closes, and a new bot shows.
  effect(() => {
    const done = form.state().done;
    if (!done) return;
    untracked(() => {
      close();
      if (route.name === "new-bot") nav().push({ name: "chat", bot: done.bot, title: done.title });
    });
  });
  effect(() => {
    const problem = form.failed();
    if (!problem) return;
    untracked(() => {
      close();
      AlertDialog.show({ title: "Couldn't open the bot", description: problem, actions: [{ id: "ok", label: "OK", role: "cancel" }] });
    });
  });
  // An edited bot that is deleted takes its sheet with it.
  if (route.name === "edit-bot") {
    effect(() => {
      if (!bots().some((bot) => bot.id === route.bot)) untracked(close);
    });
  }
  // The user asked to close the sheet (Cancel, a swipe down): it closes,
  // after asking when that would discard changes; not while it saves.
  const cancel = async () => {
    const now = untracked(closing);
    if (now === "clean") return close();
    if (now !== "unsaved") return;
    const { action } = await AlertDialog.show({
      presentation: "actionSheet",
      actions: [
        { id: "keep", label: "Keep Editing", role: "cancel" },
        { id: "discard", label: "Discard Changes", role: "destructive" },
      ],
    });
    if (action === "discard") close();
  };
  return (
    <Dialog
      presentation="pageSheet"
      // The app decides: only a clean form closes natively.
      closeOnEscape={false}
      closeOnSwipe={closing() === "clean"}
      onCancel={cancel}
      onOpenChange={({ open }) => {
        if (!open) close();
      }}
      class="flex-1"
    >
      <NavStack state={pages} class="flex-1">
        {(page) =>
          page === "form" ? (
            <FormPage
              form={form}
              title={route.name === "new-bot" ? "New Bot" : "Edit Bot"}
              autoFocus={route.name === "new-bot"}
              onCancel={cancel}
              onModel={() => pages.push("model")}
            />
          ) : (
            <ProfilePage form={form} />
          )
        }
      </NavStack>
    </Dialog>
  );
}

function FormPage(props: {
  form: Form<BotFormState>;
  title: string;
  autoFocus: boolean;
  onCancel: () => void;
  onModel: () => void;
}) {
  const { form } = props;
  const state = form.state;
  const submit = () => form.act((id) => BotForms.submit(id).catch(showProblem));
  return (
    <NavPage
      title={props.title}
      headerLargeTitle={false}
      ios={{
        headerLeftItems: [
          {
            key: "cancel",
            systemItem: "cancel",
            label: "Cancel",
            disabled: state().closing === "saving",
            onPress: props.onCancel,
          },
        ],
        headerRightItems: [
          {
            key: props.title === "New Bot" ? "create" : "save",
            label: state().action || (props.title === "New Bot" ? "Create" : "Save"),
            disabled: !state().ready,
            onPress: submit,
          },
        ],
      }}
    >
      <Scroll class="flex-1 bg-background" keyboardShouldPersistTaps="handled">
        <View class="gap-6 py-6">
          <View class="items-center">
            <BotAvatar shape={state().shape} color={state().color} size={96} />
          </View>
          <BoundName form={form} autoFocus={props.autoFocus} onSubmit={submit} />
          <If when={state().problem}>{(problem) => <Problem text={problem()} />}</If>
          <Group class="p-4">
            <Choices
              choices={state().shapes}
              locked={state().locked}
              onPick={(id) => form.act((form) => BotForms.setShape(form, id))}
              draw={(choice) => <BotAvatar shape={choice.id} color={state().color} size={34} />}
            />
          </Group>
          <Group class="p-4">
            <Choices
              choices={state().colors}
              locked={state().locked}
              onPick={(id) => form.act((form) => BotForms.setColor(form, id))}
              draw={(choice) => (
                <View
                  class={`size-7 rounded-full ${choice.edge ? "border-[0.5px] border-border" : ""}`}
                  style={{ backgroundColor: choice.rgb }}
                />
              )}
            />
          </Group>
          <If when={state().model}>
            {(row) => (
              <Section footer="Starts at the server's default provider and model. Change it later from the bot's chat.">
                <LinkRow title="Model" value={row().detail} onPress={row().opens && !state().locked ? props.onModel : null} />
              </Section>
            )}
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

/** The name field. What is typed stays here, so the caret never waits on
 * Rust; Rust gets each change. An edit starts from the bot's name. */
function BoundName(props: { form: Form<BotFormState>; autoFocus: boolean; onSubmit: () => void }) {
  const { form } = props;
  const name = signal("");
  let seeded = false;
  effect(() => {
    if (!seeded && form.loaded()) {
      seeded = true;
      name.set(untracked(form.state).name);
    }
  });
  return (
    <NameField
      value={name()}
      readonly={form.state().locked}
      autoFocus={props.autoFocus}
      onChange={(value) => {
        name.set(value);
        form.act((id) => BotForms.setName(id, value));
      }}
      onSubmit={props.onSubmit}
    />
  );
}

/** A wrapping row of choices, the picked one ringed. */
function Choices(props: {
  choices: AvatarChoice[];
  locked: boolean;
  onPick: (id: string) => void;
  draw: (choice: AvatarChoice) => JSX.Element;
}) {
  return (
    <View class="flex-row flex-wrap justify-center gap-3">
      {props.choices.map((choice) => (
        <Button
          selected={choice.picked}
          disabled={props.locked}
          accessibilityLabel={choice.label}
          onPress={() => {
            Haptics.selection();
            props.onPick(choice.id);
          }}
          class={`size-[42px] items-center justify-center rounded-full border-2 ${
            choice.picked ? "border-foreground" : "border-card"
          }`}
        >
          {props.draw(choice)}
        </Button>
      ))}
    </View>
  );
}

const NO_PICKER: ProfileLists = { providers: [], models: [], efforts: [], speeds: [] };

/** The provider, its model, the reasoning effort and the speed the new bot
 * starts with. */
function ProfilePage(props: { form: Form<BotFormState> }) {
  const { form } = props;
  const reader = signal<Accessor<ProfileLists> | null>(null);
  form.act((id) => BotForms.profilePicker(id).then(reader.set));
  const picker = () => reader()?.() ?? NO_PICKER;
  const rows = (list: PickList, options: OptionItem[]) =>
    separated(
      options.map((option) => (
        <OptionRow
        label={option.label}
        detail={option.detail}
        picked={option.picked}
        enabled={option.enabled}
        onPress={() => form.act((id) => BotForms.pickProfile(id, list, option.id))}
        />
      )),
    );
  return (
    <NavPage title="Model" headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="gap-6 py-6">
          <Section title="Provider">
            <View>{rows("provider", picker().providers)}</View>
          </Section>
          <If when={picker().models.length > 0}>
            <Section title="Model">
              <View>{rows("model", picker().models)}</View>
            </Section>
            <Section title="Reasoning">
              <View>{rows("effort", picker().efforts)}</View>
            </Section>
            <If when={picker().speeds.length > 0}>
              <Section title="Speed">
                <View>{rows("speed", picker().speeds)}</View>
              </Section>
            </If>
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

function showProblem(error: unknown) {
  AlertDialog.show({ title: "Couldn't save", description: message(error), actions: [{ id: "ok", label: "OK", role: "cancel" }] });
}

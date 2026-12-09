// The dialogs over the window: New Bot and Edit Bot (`BotForms`), a
// category's editor and the picker that moves a bot (`Categories`). One
// shows at a time (`dialog()` in the store); each opens its form in Rust
// with the dialog and closes it with the dialog.
import { type Accessor, effect, type JSX, Scroll, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import {
  type AvatarChoice,
  BotAvatar,
  type BotFormState,
  BotForms,
  type CategoryEditor,
  type MoveDialog,
  Categories,
  type OptionItem,
  type PickList,
  type ProfileLists,
} from "else-native";
import { bots } from "else-native/session";
import { type Form, useScope } from "else-native/scope";
import { divided, Group, OptionRow } from "../panels/Rows";
import { closeDialog, dialog, type DialogRoute, select } from "../store";
import { Button } from "../ui/Button";
import { alertProblem, confirm, Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Select } from "../ui/Select";
import { Note, Problem, SectionLabel } from "../ui/Text";

export function Dialogs() {
  return (
    <View>
      {() => {
        const route = dialog();
        if (!route) return null;
        return untracked(() => shown(route));
      }}
    </View>
  );
}

function shown(route: DialogRoute): JSX.Element {
  switch (route.kind) {
    case "new-bot":
    case "edit-bot":
      return <BotFormDialog route={route} />;
    case "category":
      return <CategoryDialog category={route.category} />;
    case "move":
      return <MoveBotDialog bot={route.bot} />;
  }
}

/** Closes the dialog only if it is still `route`: another may have replaced it. */
function closeIf(route: DialogRoute) {
  if (untracked(dialog) === route) closeDialog();
}

const NO_FORM: BotFormState = {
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

/** Create bot, or Edit Bot (rename and avatar). Closing with unsaved
 * changes asks first; while it saves it stays, so the server's answer
 * finds it. Create bot is GPUI's two columns: the avatar studio, then the
 * name, the category and the model. */
function BotFormDialog(props: { route: Extract<DialogRoute, { kind: "new-bot" | "edit-bot" }> }) {
  const route = props.route;
  const isNew = route.kind === "new-bot";
  const form = useScope(
    () => (route.kind === "new-bot" ? BotForms.openNew() : BotForms.openEdit(route.bot)),
    (id) => BotForms.state(id),
    (id) => BotForms.close(id),
    NO_FORM,
  );
  const state = form.state;
  const close = () => closeIf(route);
  // The server took the form: the dialog closes and a new bot shows.
  effect(() => {
    const done = state().done;
    if (!done) return;
    untracked(() => {
      close();
      if (isNew) select(done.bot);
    });
  });
  effect(() => {
    const problem = form.failed();
    if (problem) untracked(() => {
      close();
      alertProblem("Couldn't open the bot")(problem);
    });
  });
  // An edited bot deleted meanwhile takes its dialog with it.
  if (route.kind === "edit-bot") {
    effect(() => {
      if (!bots().some((bot) => bot.id === route.bot)) untracked(close);
    });
  }
  const cancel = async () => {
    const now = untracked(state).closing;
    if (now === "clean") return close();
    if (now !== "unsaved") return;
    if (await confirm("Discard your changes?", "What you changed in this bot is not saved.", "Discard")) close();
  };
  const submit = () => form.act((id) => BotForms.submit(id).catch(alertProblem("Couldn't save")));
  // What is typed stays here, so the caret never waits on Rust.
  const name = signal("");
  let seeded = false;
  effect(() => {
    if (!seeded && form.loaded()) {
      seeded = true;
      name.set(untracked(state).name);
    }
  });
  const setName = (value: string) => {
    name.set(value);
    form.act((id) => BotForms.setName(id, value));
  };
  if (isNew) {
    return (
      <Dialog
        open
        large
        testID="bot-form"
        title="Create bot"
        description="A new bot for whatever you have in mind."
        onOpenChange={(open) => {
          if (!open) cancel();
        }}
        footer={
          <>
            <Button label="Cancel" disabled={state().closing === "saving"} onPress={cancel} />
            <Button
              label={state().closing === "saving" ? "Creating…" : "Create bot"}
              variant="primary"
              disabled={!state().ready}
              onPress={submit}
            />
          </>
        }
      >
        <View class="flex-row gap-8">
          <AvatarStudio form={form} />
          <View class="flex-1 gap-5">
            <Field
              label="Bot name"
              placeholder="e.g. Research"
              value={name()}
              autoFocus
              readonly={state().locked}
              onChange={setName}
              onSubmit={submit}
            />
            <If when={state().categories.length > 0}>
              <Select
                label="Category"
                value={state().categories.find((option) => option.picked)?.id ?? UNASSIGNED}
                placeholder="Unassigned"
                items={state().categories.map((option) => ({ value: option.id ?? UNASSIGNED, title: option.label }))}
                disabled={state().locked}
                onChange={(value) =>
                  form.act((id) =>
                    BotForms.setCategory(id, value === UNASSIGNED ? null : value).catch(alertProblem("Couldn't pick it")),
                  )
                }
              />
            </If>
            <If when={state().model}>
              {(row) => (
                <View class="gap-1.5">
                  <SectionLabel text="Model" />
                  <If when={row().opens} else={<Note text={row().detail} />}>
                    <ProfilePicker form={form} locked={state().locked} />
                  </If>
                </View>
              )}
            </If>
            <If when={state().problem}>{(problem) => <Problem text={problem()} />}</If>
          </View>
        </View>
      </Dialog>
    );
  }
  return (
    <Dialog
      open
      wide
      testID="bot-form"
      title="Edit Bot"
      onOpenChange={(open) => {
        if (!open) cancel();
      }}
      footer={
        <>
          <Button label="Cancel" disabled={state().closing === "saving"} onPress={cancel} />
          <Button
            label={state().action || "Save"}
            variant="primary"
            disabled={!state().ready}
            onPress={submit}
          />
        </>
      }
    >
      <View class="flex-row gap-4">
        <BotAvatar shape={state().shape} color={state().color} size={64} live />
        <View class="flex-1 gap-3">
          <Field
            label="Name"
            value={name()}
            autoFocus
            readonly={state().locked}
            onChange={setName}
            onSubmit={submit}
          />
          <If when={state().problem}>{(problem) => <Problem text={problem()} />}</If>
        </View>
      </View>
      <View class="gap-1.5">
        <SectionLabel text="Shape" />
        <Choices
          choices={state().shapes}
          locked={state().locked}
          onPick={(id) => form.act((f) => BotForms.setShape(f, id))}
          draw={(choice) => <BotAvatar shape={choice.id} color={state().color} size={24} />}
        />
      </View>
      <View class="gap-1.5">
        <SectionLabel text="Color" />
        <Choices
          choices={state().colors}
          locked={state().locked}
          onPick={(id) => form.act((f) => BotForms.setColor(f, id))}
          draw={(choice) => (
            <View
              class={`size-5 rounded-full ${choice.edge ? "border border-border" : ""}`}
              // A swatch is data: the color the server names.
              style={{ backgroundColor: choice.rgb }}
            />
          )}
        />
      </View>
    </Dialog>
  );
}

/** The Select's value for Unassigned, which has no id. */
const UNASSIGNED = "unassigned";

/** Create bot's avatar studio: the 120 pt preview and its "Color · Shape"
 * caption, then the compact picker, as GPUI's `AvatarPicker::compact`. */
function AvatarStudio(props: { form: Form<BotFormState> }) {
  const state = props.form.state;
  const label = (choices: AvatarChoice[]) => choices.find((choice) => choice.picked)?.label ?? "";
  const plain = () => state().shape === "star" && state().color === "blue";
  return (
    <View class="w-[256px] items-center gap-5">
      <View class="items-center gap-2">
        <BotAvatar shape={state().shape} color={state().color} size={120} live />
        <Text class="text-xs text-muted-foreground">{`${label(state().colors)} · ${label(state().shapes)}`}</Text>
      </View>
      <View class="w-[256px] gap-2">
        <View class="h-7 flex-row items-center justify-between">
          <SectionLabel text="Shape" />
          <Button
            label="Reset"
            size="sm"
            variant="ghost"
            icon="undo"
            accessibilityLabel="Reset avatar"
            disabled={state().locked || plain()}
            onPress={() =>
              props.form.act(async (id) => {
                await BotForms.setShape(id, "star");
                await BotForms.setColor(id, "blue");
              })
            }
          />
        </View>
        <Choices
          choices={state().shapes}
          locked={state().locked}
          onPick={(id) => props.form.act((f) => BotForms.setShape(f, id))}
          draw={(choice) => <BotAvatar shape={choice.id} color={state().color} size={28} />}
        />
        <View class="mt-2 h-7 flex-row items-center">
          <SectionLabel text="Color" />
        </View>
        <Choices
          choices={state().colors}
          locked={state().locked}
          onPick={(id) => props.form.act((f) => BotForms.setColor(f, id))}
          draw={(choice) => (
            <View
              class={`size-[22px] rounded-full ${choice.edge ? "border border-border" : ""}`}
              // A swatch is data: the color the server names.
              style={{ backgroundColor: choice.rgb }}
            />
          )}
        />
      </View>
    </View>
  );
}

/** A wrapping row of choices, the picked one ringed; a locked row only
 * shows the pick. */
function Choices(props: {
  choices: AvatarChoice[];
  locked: boolean;
  onPick: (id: string) => void;
  draw: (choice: AvatarChoice) => JSX.Element;
}) {
  return (
    <View class="flex-row flex-wrap gap-1.5">
      {props.choices.map((choice) => (
        <BaseButton
          accessibilityLabel={choice.label}
          accessibilityState={{ selected: choice.picked, disabled: props.locked }}
          disabled={props.locked}
          onPress={() => props.onPick(choice.id)}
          class={`size-8 items-center justify-center rounded-full border-2 ${
            props.locked ? (choice.picked ? "" : "opacity-40") : "cursor-pointer hover:bg-hover"
          } ${choice.picked ? "border-primary" : "border-transparent"}`}
        >
          {props.draw(choice)}
        </BaseButton>
      ))}
    </View>
  );
}

const NO_PICKER: ProfileLists = { providers: [], models: [], efforts: [], speeds: [] };

/** The provider, model, reasoning and speed the new bot starts with. */
function ProfilePicker(props: { form: Form<BotFormState>; locked: boolean }) {
  const reader = signal<Accessor<ProfileLists> | null>(null);
  props.form.act((id) => BotForms.profilePicker(id).then(reader.set));
  const picker = () => reader()?.() ?? NO_PICKER;
  const rows = (list: PickList, options: OptionItem[]) =>
    divided(
      options.map((option) => (
        <OptionRow
          label={option.label}
          detail={option.detail}
          picked={option.picked}
          enabled={option.enabled && !props.locked}
          fresh={option.fresh}
          onRecheck={
            list === "provider"
              ? async () => {
                  const id = props.form.handle();
                  if (id !== null) await BotForms.recheck(id, option.id).catch(alertProblem("Couldn't check it"));
                }
              : undefined
          }
          onPress={() => props.form.act((id) => BotForms.pickProfile(id, list, option.id))}
        />
      )),
    );
  return (
    <Scroll class="max-h-[260px]" contentClass="gap-4">
      <Group title="Provider">
        <View>{rows("provider", picker().providers)}</View>
      </Group>
      <If when={picker().models.length > 0}>
        <Group title="Model">
          <View>{rows("model", picker().models)}</View>
        </Group>
        <Group title="Reasoning">
          <View>{rows("effort", picker().efforts)}</View>
        </Group>
      </If>
      <If when={picker().speeds.length > 0}>
        <Group title="Speed">
          <View>{rows("speed", picker().speeds)}</View>
        </Group>
      </If>
    </Scroll>
  );
}

const NO_EDITOR: CategoryEditor = {
  title: "",
  name: "",
  action: "",
  canSave: false,
  existing: false,
  canMoveUp: false,
  canMoveDown: false,
  idle: true,
  problem: null,
  done: false,
};

/** Creates a category (`category` null) or edits one: its name, its place,
 * or deleting it, which moves its bots to Unassigned. */
function CategoryDialog(props: { category: string | null }) {
  const route = untracked(dialog)!;
  const form = useScope(
    () => Categories.openEditor(props.category),
    (id) => Categories.editor(id),
    (id) => Categories.close(id),
    NO_EDITOR,
  );
  const state = form.state;
  const name = signal("");
  let seeded = false;
  effect(() => {
    if (!seeded && form.loaded()) {
      seeded = true;
      name.set(untracked(state).name);
    }
  });
  effect(() => {
    if (state().done) untracked(() => closeIf(route));
  });
  const save = () => form.act((id) => Categories.saveCategory(id).catch(alertProblem("Couldn't save")));
  const move = (by: number) => form.act((id) => Categories.moveCategory(id, by).catch(alertProblem("Couldn't move")));
  const remove = () =>
    form.act(async (id) => {
      const prompt = await Categories.deletePrompt(id);
      if (await confirm(prompt.title, prompt.description, "Delete")) {
        await Categories.deleteCategory(id).catch(alertProblem("Couldn't delete"));
      }
    });
  return (
    <Dialog
      open
      title={props.category === null ? "New category" : "Rename category"}
      onOpenChange={(open) => !open && closeIf(route)}
      footer={
        <>
          <Button label="Cancel" onPress={() => closeIf(route)} />
          <Button
            // The GPUI dialog's words; the phone's header says Save or Create.
            label={props.category === null ? "Create category" : "Rename"}
            variant="primary"
            disabled={!state().canSave}
            onPress={save}
          />
        </>
      }
    >
      <Field
        label="Category name"
        value={name()}
        autoFocus
        error={state().problem}
        onChange={(value) => {
          name.set(value);
          form.act((id) => Categories.setEditorName(id, value));
        }}
        onSubmit={() => untracked(state).canSave && save()}
      />
      <If when={state().existing}>
        <View class="flex-row flex-wrap gap-2">
          <Button label="Move Up" size="sm" disabled={!state().canMoveUp} onPress={() => move(-1)} />
          <Button label="Move Down" size="sm" disabled={!state().canMoveDown} onPress={() => move(1)} />
          <View class="flex-1" />
          <Button label="Delete Category…" size="sm" variant="quiet-destructive" disabled={!state().idle} onPress={remove} />
        </View>
      </If>
    </Dialog>
  );
}

const NO_MOVE: MoveDialog = { title: "", options: [], canMove: false, moving: false, problem: null, done: false };

/** GPUI's "Move {bot}": choose a category, or Unassigned, then Move. */
function MoveBotDialog(props: { bot: string }) {
  const route = untracked(dialog)!;
  const form = useScope(
    () => Categories.openPicker(props.bot),
    (id) => Categories.mover(id),
    (id) => Categories.close(id),
    NO_MOVE,
  );
  const state = form.state;
  effect(() => {
    if (state().done) untracked(() => closeIf(route));
  });
  const move = () => form.act((id) => Categories.moveBot(id).catch(alertProblem("Couldn't move the bot")));
  return (
    <Dialog
      open
      title={state().title}
      description="Only its place in the sidebar changes. Tab to a category, Space to choose, Enter moves, Esc closes."
      onOpenChange={(open) => !open && closeIf(route)}
      footer={
        <>
          <Button label="Cancel" variant="ghost" onPress={() => closeIf(route)} />
          <Button label="Move" variant="primary" disabled={!state().canMove} onPress={move} />
        </>
      }
    >
      <Group>
        <View>
          {divided(
            state().options.map((option) => (
              <OptionRow
                label={option.label}
                picked={option.chosen}
                enabled={!state().moving}
                onPress={() => form.act((id) => Categories.chooseMove(id, option.id ?? null))}
              />
            )),
          )}
        </View>
      </Group>
      <If when={state().problem}>{(problem) => <Problem text={problem()} />}</If>
    </Dialog>
  );
}

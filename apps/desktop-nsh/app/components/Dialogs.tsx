// The dialogs over the window: New Bot and Edit Bot (`BotForms`), a
// category's editor and the picker that moves a bot (`Categories`). One
// shows at a time (`dialog()` in the store); each opens its form in Rust
// with the dialog and closes it with the dialog.
import { type Accessor, effect, type JSX, Scroll, signal, untracked, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import {
  type AvatarChoice,
  BotAvatar,
  type BotFormState,
  BotForms,
  type CategoryEditor,
  type CategoryPicker,
  Categories,
  type OptionItem,
  type PickList,
  type ProfileLists,
} from "else-native";
import { bots } from "else-native/session";
import { type Form, useScope } from "else-native/scope";
import { divided, Group, LinkRow, OptionRow } from "../panels/Rows";
import { closeDialog, dialog, type DialogRoute, select } from "../store";
import { Button } from "../ui/Button";
import { alertProblem, confirm, Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";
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
      return <MoveDialog bot={route.bot} />;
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
  done: null,
};

/** New Bot, or Edit Bot (rename and avatar). Closing with unsaved changes
 * asks first; while it saves it stays, so the server's answer finds it. */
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
  const picking = signal(false);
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
  return (
    <Dialog
      open
      wide
      testID="bot-form"
      title={isNew ? "New Bot" : "Edit Bot"}
      onOpenChange={(open) => {
        if (!open) cancel();
      }}
      footer={
        <>
          <Button label="Cancel" disabled={state().closing === "saving"} onPress={cancel} />
          <Button
            label={state().action || (isNew ? "Create" : "Save")}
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
            onChange={(value) => {
              name.set(value);
              form.act((id) => BotForms.setName(id, value));
            }}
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
      <If when={state().model}>
        {(row) => (
          <View class="gap-1.5">
            <Group note="Starts at the server's default provider and model. Change it later from the bot's details.">
              <LinkRow
                title="Model"
                value={row().detail}
                onPress={row().opens && !state().locked ? () => picking.update((open) => !open) : null}
              />
            </Group>
            <If when={picking() && !state().locked}>
              <ProfilePicker form={form} />
            </If>
          </View>
        )}
      </If>
    </Dialog>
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
function ProfilePicker(props: { form: Form<BotFormState> }) {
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
          enabled={option.enabled}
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

const NO_CHOICES: CategoryPicker = { options: [], problem: null };

/** Moves `bot` into a category, or out to Unassigned. */
function MoveDialog(props: { bot: string }) {
  const route = untracked(dialog)!;
  const form = useScope(
    () => Categories.openPicker(props.bot),
    (id) => Categories.picker(id),
    (id) => Categories.close(id),
    NO_CHOICES,
  );
  const name = () => bots().find((bot) => bot.id === props.bot)?.name ?? "the bot";
  return (
    <Dialog
      open
      title="Move to Category"
      description={`Where ${name()} shows in the sidebar.`}
      onOpenChange={(open) => !open && closeIf(route)}
      footer={<Button label="Done" variant="primary" onPress={() => closeIf(route)} />}
    >
      <Group>
        <View>
          {divided(
            form.state().options.map((option) => (
              <OptionRow
                label={option.label}
                picked={option.picked}
                onPress={() => form.act((id) => Categories.pickCategory(id, option.id ?? null).catch(alertProblem("Couldn't move the bot")))}
              />
            )),
          )}
        </View>
      </Group>
      <If when={form.state().problem}>{(problem) => <Problem text={problem()} />}</If>
      <If when={form.state().options.length === 1}>
        <Note text="No categories yet. Create one with New Category." />
      </If>
    </Dialog>
  );
}

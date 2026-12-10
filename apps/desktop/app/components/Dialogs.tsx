// The dialogs over the window: New Bot and Edit Bot (`BotForms`), a
// category's editor and the picker that moves a bot (`Categories`), and a
// bot's rules (`RulesDialog`). One
// shows at a time (`dialog()` in the store); each opens its form in Rust
// with the dialog and closes it with the dialog.
import { type Accessor, Clipboard, effect, type JSX, Scroll, type Signal, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton, Radio, RadioGroup } from "nsh/base";
import {
  type AvatarChoice,
  BotAvatar,
  type BotFormState,
  BotForms,
  type BotPicker,
  type CategoryEditor,
  type MoveDialog,
  Categories,
  type OptionItem,
  type PickList,
  type ProfileLists,
} from "else-native";
import { bots } from "else-native/session";
import { type Form, useScope } from "else-native/scope";
import { divided } from "../panels/Rows";
import { setupCommand } from "../panels/ruleText";
import { RulesDialog } from "../panels/RulesDialog";
import { closeDialog, dialog, type DialogRoute, select } from "../store";
import { Button } from "../ui/Button";
import { alertProblem, confirm, Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { Segments } from "../ui/Segments";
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
    case "rules":
      return <RulesDialog route={route} />;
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
        asks={state().closing !== "clean"}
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
          <View class="flex-1 gap-4">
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
              <View class="gap-1.5">
                <Text class="text-xs font-medium text-muted-foreground">Category</Text>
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
              </View>
            </If>
            <If when={state().model}>
              {(row) => (
                <If when={row().opens} else={<Note text={row().detail} />}>
                  <ProfilePicker form={form} locked={state().locked} />
                </If>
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
      asks={state().closing !== "clean"}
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

/** The provider, model, reasoning and speed the new bot starts with, as
 * GPUI's picker in its tabs form: the providers as a segmented row, then
 * the browsed one's models (featured ones as cards, the rest under More
 * models) or why it cannot run, then the reasoning and speed picked. A
 * provider that runs is picked as it is browsed. */
function ProfilePicker(props: { form: Form<BotFormState>; locked: boolean }) {
  const reader = signal<Accessor<ProfileLists> | null>(null);
  props.form.act((id) => BotForms.profilePicker(id).then(reader.set));
  const picker = () => reader()?.() ?? NO_PICKER;
  const browsing = signal<string | null>(null);
  const browsed = () => {
    const providers = picker().providers;
    return (
      providers.find((p) => p.id === browsing()) ?? providers.find((p) => p.picked) ?? providers[0] ?? null
    );
  };
  const pick = (list: PickList, id: string) =>
    props.form.act((form) => BotForms.pickProfile(form, list, id).catch(alertProblem("Couldn't pick it")));
  const browse = (id: string) => {
    browsing.set(id);
    const provider = untracked(picker).providers.find((p) => p.id === id);
    if (provider?.enabled && !provider.picked) pick("provider", id);
  };
  return (
    <View class="gap-4">
      <View class="gap-2">
        <FieldLabel text="Provider" />
        <Segments
          label="Provider"
          grow
          disabled={props.locked}
          value={browsed()?.id ?? ""}
          onChange={browse}
          items={picker().providers.map((p) => ({ value: p.id, label: p.label }))}
        />
      </View>
      <If when={browsed()}>
        {(provider) => (
          <If
            when={provider().enabled}
            else={<SetupNotice form={props.form} provider={provider()} locked={props.locked} />}
          >
            <If when={provider().picked}>
              <Models models={picker().models} locked={props.locked} onPick={(id) => pick("model", id)} />
            </If>
          </If>
        )}
      </If>
      <If when={picker().efforts.length > 0}>
        <View class="gap-2">
          <FieldLabel text="Reasoning" />
          <Segments
            label="Reasoning"
            grow
            disabled={props.locked || !picker().efforts.every((e) => e.enabled)}
            value={picker().efforts.find((e) => e.picked)?.id ?? ""}
            onChange={(id) => pick("effort", id)}
            items={picker().efforts.map((e) => ({ value: e.id, label: shortEffort(e) }))}
          />
        </View>
      </If>
      <If when={picker().speeds.length > 0}>
        <View class="gap-2">
          <FieldLabel text="Speed" />
          <Segments
            label="Speed"
            grow
            disabled={props.locked || !picker().speeds.every((e) => e.enabled)}
            value={picker().speeds.find((e) => e.picked)?.id ?? ""}
            onChange={(id) => pick("speed", id)}
            items={picker().speeds.map((e) => ({
              value: e.id,
              label: e.label,
              icon: e.id === "default" ? ("clock" as const) : ("zap" as const),
            }))}
          />
        </View>
      </If>
    </View>
  );
}

/** A form field's label, as Bot name's. */
function FieldLabel(props: { text: string }) {
  return <Text class="text-xs font-medium text-muted-foreground">{props.text}</Text>;
}

/** GPUI's short reasoning labels, so five fit the row. */
function shortEffort(effort: OptionItem): string {
  if (effort.id === "medium") return "Med";
  if (effort.id === "xhigh") return "X-High";
  return effort.label;
}

/** The browsed provider's models: featured ones as cards two to a row, the
 * rest in a list under More models. */
function Models(props: { models: OptionItem[]; locked: boolean; onPick: (id: string) => void }) {
  const featured = () => props.models.filter((m) => m.featured);
  const older = () => props.models.filter((m) => !m.featured);
  const more = signal(false);
  const open = () => more() || older().some((m) => m.picked);
  return (
    <Scroll class="max-h-[320px]" contentClass="gap-3">
      <View class="-m-1 flex-row flex-wrap">
        {featured().map((model) => (
          <View class="w-1/2 p-1">
            <BaseButton
              onPress={() => props.onPick(model.id)}
              disabled={props.locked}
              accessibilityLabel={model.label}
              accessibilityState={{ selected: model.picked }}
              class={`flex-row items-center gap-2 rounded-(--radius) border p-3 ${
                model.picked ? "border-primary bg-selected" : "border-border"
              } ${props.locked ? "" : "cursor-pointer hover:bg-hover"}`}
            >
              <ModelName model={model} />
              <View
                class={`size-4 items-center justify-center rounded-full border-2 ${
                  model.picked ? "border-primary" : "border-border"
                }`}
              >
                <If when={model.picked}>
                  <View class="size-2 rounded-full bg-primary" />
                </If>
              </View>
            </BaseButton>
          </View>
        ))}
      </View>
      <If when={older().length > 0}>
        <View class="gap-1.5 px-1">
          <View class="flex-row">
            <Button
              label={`More models (${older().length})`}
              icon={open() ? "chevron-up" : "chevron-down"}
              variant="ghost"
              size="sm"
              disabled={older().some((m) => m.picked)}
              onPress={() => more.update((now) => !now)}
            />
          </View>
          <If when={open()}>
            <View class="overflow-hidden rounded-(--radius) border border-border">
              {divided(
                older().map((model) => (
                  <BaseButton
                    onPress={() => props.onPick(model.id)}
                    disabled={props.locked}
                    accessibilityLabel={model.label}
                    accessibilityState={{ selected: model.picked }}
                    class={`flex-row items-center gap-2 px-3 py-1.5 ${model.picked ? "bg-selected" : ""} ${
                      props.locked ? "" : "cursor-pointer hover:bg-hover"
                    }`}
                  >
                    <ModelName model={model} />
                    <If when={model.picked}>
                      <Icon name="check" tone="primary" label="Selected" />
                    </If>
                  </BaseButton>
                )),
              )}
            </View>
          </If>
        </View>
      </If>
    </Scroll>
  );
}

/** A model's name over its exact ID, with a New badge. */
function ModelName(props: { model: OptionItem }) {
  return (
    <View class="flex-1 gap-0.5">
      <View class="flex-row items-center gap-1.5">
        <Text class="line-clamp-1 shrink text-sm font-medium text-foreground">{props.model.label}</Text>
        <If when={props.model.fresh}>
          <View class="rounded-full bg-primary/15 px-1.5">
            <Text class="text-xs font-medium text-primary">New</Text>
          </View>
        </If>
      </View>
      <Text class="line-clamp-1 font-mono text-xs text-muted-foreground">{props.model.id}</Text>
    </View>
  );
}

/** Why the browsed provider cannot run: one warning line, the server's
 * reason behind Details, Check again, and the setup command to copy when
 * the reason names one. */
function SetupNotice(props: { form: Form<BotFormState>; provider: OptionItem; locked: boolean }) {
  const explained = signal(false);
  const checking = signal(false);
  const failed = signal<string | null>(null);
  const copied = signal(false);
  const reason = () => props.provider.detail ?? `${props.provider.label} is not available on this computer.`;
  const command = () => setupCommand(reason());
  const recheck = async () => {
    const id = props.form.handle();
    if (id === null || untracked(checking)) return;
    checking.set(true);
    failed.set(null);
    try {
      await BotForms.recheck(id, props.provider.id);
    } catch (error) {
      failed.set(error instanceof Error ? error.message : String(error));
    } finally {
      checking.set(false);
    }
  };
  return (
    <View class="gap-2">
      <View class="flex-row items-center gap-1.5">
        <Icon name="triangle-alert" tone="warning" />
        <Text class="line-clamp-1 shrink text-[13px] leading-[18px] text-warning">
          {`${props.provider.label} isn't available yet.`}
        </Text>
        <Button
          label={explained() ? "Hide details" : "Details"}
          icon={explained() ? "chevron-up" : "chevron-down"}
          variant="ghost"
          size="sm"
          onPress={() => explained.update((now) => !now)}
        />
      </View>
      <If when={explained()}>
        <Text class="text-xs text-muted-foreground">{reason()}</Text>
      </If>
      <View class="flex-row items-center gap-2">
        <Button
          label={checking() ? "Checking…" : "Check again"}
          icon="refresh-cw"
          size="sm"
          disabled={props.locked || checking()}
          onPress={recheck}
        />
        <If when={failed()}>
          {(why) => <Text class="shrink text-xs text-destructive">{`Couldn't check. ${why()}`}</Text>}
        </If>
      </View>
      <If when={command()}>
        {(text) => (
          <View class="flex-row items-center gap-2 rounded-(--radius) bg-muted py-1 pr-1 pl-3">
            <Text class="line-clamp-1 flex-1 font-mono text-xs text-foreground">{`$ ${text()}`}</Text>
            <Button
              label={copied() ? "Copied" : "Copy"}
              icon={copied() ? "check" : "copy"}
              variant="ghost"
              size="sm"
              accessibilityLabel={`Copy ${text()}`}
              onPress={() => {
                Clipboard.writeText(text());
                copied.set(true);
              }}
            />
          </View>
        )}
      </If>
    </View>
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
  locked: false,
  stage: "draft",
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
  if (props.category === null) return <NewCategoryDialog form={form} name={name} save={save} close={() => closeIf(route)} />;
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

const NO_BOTS: BotPicker = {
  bots: [],
  picked: [],
  count: "No bots selected",
  allLabel: "All bots",
  unassignedLabel: "Unassigned",
  filter: "all",
  search: "",
  selectShown: null,
  empty: null,
  moves: null,
};

/** GPUI's New category: the name and a sidebar preview, then the bots to
 * add, searched and filtered, with how many are picked in the footer. */
function NewCategoryDialog(props: {
  form: Form<CategoryEditor>;
  name: Signal<string>;
  save: () => void;
  close: () => void;
}) {
  const state = props.form.state;
  const reader = signal<Accessor<BotPicker> | null>(null);
  // Read once the editor has opened in Rust: its handle comes later.
  effect(() => {
    const id = props.form.handle();
    if (id !== null) untracked(() => Categories.botPicker(id).then(reader.set, alertProblem("Couldn't list the bots")));
  });
  const picker = () => reader()?.() ?? NO_BOTS;
  const search = signal("");
  const act = (run: (id: number) => Promise<unknown>) => props.form.act((id) => run(id).catch(alertProblem("Couldn't change it")));
  const action = () =>
    state().stage === "adding" ? "Retry adding bots" : state().stage === "inDoubt" ? "Retry create" : "Create category";
  return (
    <Dialog
      open
      large
      title="New category"
      description="Give your bots a place to belong."
      onOpenChange={(open) => !open && props.close()}
      footer={
        <>
          <View class="flex-1 flex-row items-center gap-2">
            <Icon name="users" tone="primary" />
            <Text class="text-xs text-muted-foreground">{picker().count}</Text>
          </View>
          <Button label="Cancel" variant="ghost" onPress={props.close} />
          <Button
            label={state().idle ? action() : "Creating…"}
            variant="primary"
            disabled={!state().canSave}
            onPress={props.save}
          />
        </>
      }
    >
      <View class="flex-row gap-6">
        <View class="w-[218px] gap-2 border-r border-border pr-6">
          <Field
            label="Category name"
            placeholder="e.g. Everyday"
            value={props.name()}
            autoFocus
            readonly={state().locked}
            onChange={(value) => {
              props.name.set(value);
              props.form.act((id) => Categories.setEditorName(id, value));
            }}
            onSubmit={() => untracked(state).canSave && props.save()}
          />
          <Text class="mt-5 text-[10px] text-muted-foreground">SIDEBAR PREVIEW</Text>
          <View class="gap-2 rounded-(--radius) bg-sidebar p-3">
            <View class="flex-row items-center gap-2">
              <Icon name="chevron-down" tone="muted" size="xs" />
              <Icon name="folder" tone="foreground" />
              <Text class="line-clamp-1 flex-1 text-xs font-medium text-foreground">
                {props.name().trim() || "New category"}
              </Text>
              <Text class="text-xs text-muted-foreground">{String(picker().picked.length)}</Text>
            </View>
            <Scroll class="max-h-[210px]" contentClass="gap-2 pl-3">
              <If
                when={picker().picked.length > 0}
                else={<Text class="text-xs text-muted-foreground">Your bots will appear here.</Text>}
              >
                <Each of={picker().picked} key={(bot) => bot.id}>
                  {(bot) => (
                    <View class="flex-row items-center gap-2">
                      <BotAvatar shape={bot().shape} color={bot().color} size={24} />
                      <Text class="line-clamp-1 flex-1 text-xs text-foreground">
                        {bot().name}
                      </Text>
                    </View>
                  )}
                </Each>
              </If>
            </Scroll>
          </View>
          <Text class="text-xs text-muted-foreground">A little more order in your sidebar.</Text>
        </View>
        <View class="flex-1 gap-2.5">
          <View class="flex-row items-center justify-between gap-2">
            <View class="flex-row gap-2">
              <Text class="text-xs font-medium text-foreground">Add bots</Text>
              <Text class="text-xs text-muted-foreground">Optional</Text>
            </View>
            <Button
              label={picker().selectShown ?? "Select shown"}
              size="sm"
              variant="ghost"
              disabled={picker().selectShown === null || state().locked}
              onPress={() => act((id) => Categories.selectShown(id))}
            />
          </View>
          <Field
            label="Search bots"
            placeholder="Search bots…"
            value={search()}
            onChange={(value) => {
              search.set(value);
              act((id) => Categories.searchBots(id, value));
            }}
          />
          <Segments
            label="Which bots"
            items={[
              { value: "all", label: picker().allLabel },
              { value: "unassigned", label: picker().unassignedLabel },
            ]}
            value={picker().filter}
            onChange={(value) => act((id) => Categories.filterBots(id, value))}
          />
          <Scroll class="h-[300px]" contentClass="gap-1">
            <If when={picker().empty}>
              {(text) => <Text class="py-6 text-center text-xs text-muted-foreground">{text()}</Text>}
            </If>
            <Each of={picker().bots} key={(bot) => bot.id}>
              {(bot) => (
                <BaseButton
                  accessibilityLabel={bot().label}
                  accessibilityState={{ selected: bot().picked, disabled: !bot().enabled }}
                  disabled={!bot().enabled}
                  onPress={() => act((id) => Categories.toggleBot(id, bot().id))}
                  class={`flex-row items-center gap-2.5 rounded-(--radius) p-2 ${bot().picked ? "bg-selected" : ""} ${
                    bot().enabled ? `cursor-pointer ${bot().picked ? "" : "hover:bg-hover"}` : "opacity-60"
                  }`}
                >
                  <BotAvatar shape={bot().shape} color={bot().color} size={30} />
                  <View class="flex-1 gap-1">
                    <Text class="line-clamp-1 text-xs font-medium text-foreground">
                      {bot().name}
                    </Text>
                    <Text class="line-clamp-1 text-[10px] text-muted-foreground">
                      {bot().subtitle}
                    </Text>
                  </View>
                  <View
                    class={`size-4 items-center justify-center rounded-[4px] border ${
                      bot().picked ? "border-primary bg-primary" : "border-input bg-background"
                    }`}
                  >
                    <If when={bot().picked}>
                      <Icon name="check" tone="on-primary" size="xs" />
                    </If>
                  </View>
                </BaseButton>
              )}
            </Each>
          </Scroll>
          <If when={picker().moves}>
            {(text) => (
              <View class="flex-row items-start gap-2">
                <Icon name="arrow-right" tone="muted" />
                <Text class="flex-1 text-xs text-muted-foreground">{text()}</Text>
              </View>
            )}
          </If>
          <If when={state().problem}>{(problem) => <Problem text={problem()} />}</If>
        </View>
      </View>
    </Dialog>
  );
}

const NO_MOVE: MoveDialog = { title: "", options: [], canMove: false, moving: false, problem: null, done: false };

/** GPUI's "Move {bot}": a radio for each category, then Unassigned; Move
 * applies the choice. Enter moves too. As in GPUI it sits near the top of
 * the window, 380 wide. */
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
  const move = () => {
    if (!untracked(state).canMove) return;
    form.act((id) => Categories.moveBot(id).catch(alertProblem("Couldn't move the bot")));
  };
  return (
    <Dialog
      open
      narrow
      top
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
      <View
        class="-mt-2"
        onKeyDown={(e) => {
          if (e.key === "Enter") move();
        }}
      >
        <RadioGroup axis="vertical" accessibilityLabel="Category">
          {state().options.map((option) => (
            <Radio
              checked={option.chosen}
              disabled={state().moving}
              onChange={() => form.act((id) => Categories.chooseMove(id, option.id ?? null))}
              class={`group h-[30px] flex-row items-center gap-2 ${state().moving ? "" : "cursor-pointer"}`}
            >
              <View
                class={`size-4 items-center justify-center rounded-full border ${
                  option.chosen ? "border-primary bg-primary" : "border-input bg-secondary"
                }`}
              >
                <If when={option.chosen}>
                  <Icon name="check" tone="on-primary" size="2xs" />
                </If>
              </View>
              <Text class="text-sm text-foreground">{option.label}</Text>
            </Radio>
          ))}
        </RadioGroup>
      </View>
      <If when={state().problem}>{(problem) => <Problem text={problem()} />}</If>
    </Dialog>
  );
}

// Categories group the bot list, as the desktop's sidebar does: the list
// of them, a page to create one or to rename, move or delete it, and the
// picker that moves a bot into one. The server keeps them and their order
// for every device; the bot list follows its live updates. The editor and
// the picker are Rust's (`else-native`'s `Categories`).
import { type Accessor, effect, Scroll, signal, untracked, View } from "nsh";
import { AlertDialog, NavPage } from "nsh/base";
import { type CategoryEditor, type CategoryPicker, type CategoryRow, Categories } from "else-native";
import { message, useForm } from "../components/forms";
import { ActionRow, Card, Footnote, LinkRow, NameField, OptionRow, Section, separated } from "../components/Grouped";
import { nav, type Route } from "../nav";

/** The categories, in the owner's order, each opening its editor. */
export function CategoryList() {
  const reader = signal<Accessor<CategoryRow[]> | null>(null);
  Categories.list().then(reader.set);
  const list = () => reader()?.() ?? [];
  return (
    <NavPage title="Categories" headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="py-6">
          <Section footer="Categories group your bots here and on the desktop. Move a bot into one from its details.">
            <View>
              {separated([
                ...list().map((category) => (
                  <LinkRow
                    title={category.name}
                    value={category.bots}
                    onPress={() => nav().push({ name: "category", category: category.id })}
                  />
                )),
                <ActionRow title="New Category" onPress={() => nav().push({ name: "category", category: null })} />,
              ])}
            </View>
          </Section>
        </View>
      </Scroll>
    </NavPage>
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

/** Creates a category (`category` null) or edits one: its name, its place
 * in the list, or deleting it, which moves its bots to Unassigned. */
export function CategoryEditorPage(props: { route: Extract<Route, { name: "category" }> }) {
  const route = props.route;
  const isNew = route.category === null;
  const form = useForm(
    () => Categories.openEditor(route.category),
    (id) => Categories.editor(id),
    (id) => Categories.close(id),
    NO_EDITOR,
  );
  const state = form.state;
  // What is typed stays here, so the caret never waits on Rust.
  const name = signal("");
  let seeded = false;
  effect(() => {
    if (!seeded && form.loaded()) {
      seeded = true;
      name.set(untracked(state).name);
    }
  });
  // A save or the delete went through: the page goes.
  effect(() => {
    if (state().done) untracked(() => nav().remove(route));
  });
  const save = () => form.act((id) => Categories.saveCategory(id).catch(alertProblem));
  const move = (by: number) => form.act((id) => Categories.moveCategory(id, by).catch(alertProblem));
  const remove = () =>
    form.act(async (id) => {
      const prompt = await Categories.deletePrompt(id);
      const { action } = await AlertDialog.show({
        title: prompt.title,
        description: prompt.description,
        actions: [
          { id: "cancel", label: "Cancel", role: "cancel" },
          { id: "delete", label: "Delete", role: "destructive" },
        ],
      });
      if (action === "delete") await Categories.deleteCategory(id).catch(alertProblem);
    });
  return (
    <NavPage
      title={isNew ? "New Category" : "Category"}
      headerLargeTitle={false}
      ios={{
        headerRightItems: [
          { key: "save", label: isNew ? "Create" : "Save", disabled: !state().canSave, onPress: save },
        ],
      }}
    >
      <Scroll class="flex-1 bg-background" keyboardShouldPersistTaps="handled">
        <View class="gap-6 py-6">
          <View>
            <NameField
              value={name()}
              autoFocus={isNew}
              onChange={(value) => {
                name.set(value);
                form.act((id) => Categories.setEditorName(id, value));
              }}
              onSubmit={() => {
                if (untracked(state).canSave) save();
              }}
            />
            <If when={state().problem}>{(problem) => <Footnote>{problem()}</Footnote>}</If>
          </View>
          <If when={state().existing}>
            <View>
              <Card>
                <View>
                  {separated([
                    <ActionRow title="Move Up" enabled={state().canMoveUp} onPress={() => move(-1)} />,
                    <ActionRow title="Move Down" enabled={state().canMoveDown} onPress={() => move(1)} />,
                  ])}
                </View>
              </Card>
              <Footnote>The order shows here and on the desktop.</Footnote>
              <View class="pt-6">
                <Card>
                  <ActionRow title="Delete Category" destructive enabled={state().idle} onPress={remove} />
                </Card>
              </View>
            </View>
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

const NO_PICKER: CategoryPicker = { options: [], problem: null };

/** Moves `bot` into a category, or out to Unassigned. */
export function CategoryPickerPage(props: { bot: string }) {
  const form = useForm(
    () => Categories.openPicker(props.bot),
    (id) => Categories.picker(id),
    (id) => Categories.close(id),
    NO_PICKER,
  );
  const state = form.state;
  return (
    <NavPage title="Category" headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="py-6">
          <Section>
            <View>
              {separated([
                ...state().options.map((option) => (
                  <OptionRow
                    label={option.label}
                    picked={option.picked}
                    onPress={() =>
                      form.act((id) => Categories.pickCategory(id, option.id).catch(alertProblem))
                    }
                  />
                )),
                <ActionRow title="New Category" onPress={() => nav().push({ name: "category", category: null })} />,
              ])}
            </View>
          </Section>
          <If when={state().problem}>{(problem) => <Footnote>{problem()}</Footnote>}</If>
        </View>
      </Scroll>
    </NavPage>
  );
}

/** A call Rust refused (the form closed, no server): said in an alert. */
function alertProblem(error: unknown) {
  AlertDialog.show({ title: "Couldn't do that", description: message(error), actions: [{ id: "ok", label: "OK", role: "cancel" }] });
}

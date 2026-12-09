// Settings → Skills: the skills installed on the server, searchable; a row
// opens to its source, files and key; a skill is deleted for every bot it
// serves. Typed keys live in this view only and go with it.
import { cleanup, effect, openUrl, Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import {
  SettingsSkills,
  type SkillDetail,
  type SkillFiles,
  type SkillRow,
  type SkillsState,
} from "else-native";
import { message, type Scope } from "else-native/scope";
import { useScope } from "else-native/scope";
import { Button, IconButton } from "../ui/Button";
import { confirm } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { Note, Problem } from "../ui/Text";
import { Chip, EmptyState, ListHeader, Outcome, PageHeading, SearchField } from "./Kit";
import type { PaneProps } from "./sections";

const LOADING: SkillsState = {
  loaded: false,
  total: 0,
  rows: [],
  count: "",
  detail: null,
  busy: false,
  problem: null,
};

type Pane = Scope<number, SkillsState>;

export function SkillsPane(props: PaneProps) {
  const pane: Pane = useScope(
    () => SettingsSkills.open(),
    (lease) => SettingsSkills.state(lease),
    (lease) => SettingsSkills.close(lease),
    LOADING,
  );
  const query = signal("");
  const state = () => pane.state();
  const remove = async (row: SkillRow) => {
    const go = await confirm(
      row.shared ? `Delete ${row.name} for every bot?` : `Delete ${row.name}?`,
      "This deletes the skill's files and its stored key. Bots using it lose access. You can ask a bot to install it again later.",
      row.shared ? "Delete for all bots" : "Delete",
    );
    if (go) pane.act((lease) => SettingsSkills.remove(lease, row.id));
  };
  return (
    <View class="flex-1 gap-5" testID="skills-pane">
      <PageHeading title="Skills" description="Installed once. Shared skills are available to every bot." />
      {() => {
        const now = state();
        if (pane.failed()) return <Problem text={pane.failed() ?? ""} />;
        if (!now.loaded)
          return (
            <View class="gap-3">
              <Outcome problem={now.problem} />
              <Note text="Loading installed skills…" />
            </View>
          );
        if (now.total === 0)
          return (
            <EmptyState
              icon="file-text"
              title="No skills installed yet"
              detail="Ask a bot to install a skill from a GitHub link."
              action="Ask a bot in chat"
              onAction={props.onClose}
            />
          );
        return null;
      }}
      <If when={state().loaded && state().total > 0}>
        <SearchField
          label="Search installed skills"
          value={query()}
          onChange={(value) => {
            query.set(value);
            pane.act((lease) => SettingsSkills.setQuery(lease, value));
          }}
        />
        <If when={state().problem}>
          {(problem) => (
            <View class="flex-row items-center gap-3">
              <View class="flex-1">
                <Problem text={problem()} />
              </View>
              <Button
                label="Retry"
                disabled={state().busy}
                onPress={() => pane.act((lease) => SettingsSkills.reload(lease))}
              />
            </View>
          )}
        </If>
        <View>
          <ListHeader count={state().count} column="Access" />
          <If
            when={state().rows.length > 0}
            else={
              <View class="gap-2 py-8">
                <Text class="text-[13px] text-foreground">No matching skills</Text>
                <Note text="Try a different name or capability." />
              </View>
            }
          >
            {state().rows.map((row) => (
              <View class="border-b border-border">
                <SkillHeader
                  row={row}
                  busy={state().busy}
                  onToggle={() => pane.act((lease) => SettingsSkills.toggle(lease, row.id))}
                  onRemove={() => remove(row)}
                />
                <If when={row.expanded ? state().detail : null}>
                  {(detail) => <Detail pane={pane} detail={detail()} busy={state().busy} onDirty={props.onDirty} />}
                </If>
              </View>
            ))}
          </If>
        </View>
        <Note text="Removing a shared skill removes it for every bot." />
      </If>
    </View>
  );
}

function SkillHeader(props: { row: SkillRow; busy: boolean; onToggle: () => void; onRemove: () => void }) {
  const row = () => props.row;
  return (
    <View class="flex-row items-center gap-3 py-4">
      <BaseButton
        onPress={props.onToggle}
        disabled={props.busy}
        accessibilityLabel={`${row().expanded ? "Collapse" : "Expand"} ${row().name}`}
        class={`flex-1 flex-row items-center gap-3 rounded-(--radius) py-1 hover:bg-hover ${props.busy ? "" : "cursor-pointer"}`}
      >
        <Icon name={row().expanded ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
        <View class="size-9 items-center justify-center rounded-(--radius) bg-secondary">
          <Icon name="file-text" size="lg" />
        </View>
        <View class="flex-1 gap-1">
          <Text class="text-[13px] font-medium text-foreground">{row().name}</Text>
          <Text class="text-xs text-muted-foreground line-clamp-1">
            {row().description}
          </Text>
        </View>
        <View class="flex-row gap-2">
          <Chip text={row().access} tone="primary" />
          <If when={row().key}>{(key) => <Chip text={key()} tone={row().keyStored ? "success" : "warning"} />}</If>
        </View>
      </BaseButton>
      <IconButton
        icon="trash"
        tone="destructive"
        label={`Delete ${row().name}`}
        disabled={props.busy}
        onPress={props.onRemove}
      />
    </View>
  );
}

type Files = { kind: "loading" } | { kind: "failed"; problem: string } | { kind: "shown"; files: SkillFiles };

function Detail(props: { pane: Pane; detail: SkillDetail; busy: boolean; onDirty: (dirty: boolean) => void }) {
  const detail = () => props.detail;
  const files = signal<Files>({ kind: "loading" });
  const chosen = signal<string | null>(null);
  props.pane.act((lease) =>
    SettingsSkills.files(lease, detail().id).then(
      (loaded) => {
        files.set({ kind: "shown", files: loaded });
        const first = loaded.files.find((f) => f.path === "SKILL.md") ?? loaded.files[0];
        chosen.set(first?.path ?? null);
      },
      (error) => files.set({ kind: "failed", problem: message(error) }),
    ),
  );
  return (
    <View class="gap-3 pb-4 pl-8">
      <Text class="text-[13px] text-foreground">{detail().description}</Text>
      <View class="flex-row">
        <BaseButton
          onPress={() => openUrl(detail().sourceUrl).catch(() => {})}
          accessibilityLabel={`Open ${detail().source}`}
          class="cursor-pointer rounded-(--radius) px-1 py-0.5 hover:bg-hover"
        >
          <Text class="text-xs text-primary">{detail().source}</Text>
        </BaseButton>
      </View>
      <Note text={detail().byline} />
      {() => {
        const now = files();
        if (now.kind === "loading") return <Note text="Loading file…" />;
        if (now.kind === "failed") return <Problem text={now.problem} />;
        const open = now.files.files.find((f) => f.path === chosen());
        return (
          <View class="flex-row gap-3 rounded-(--radius-lg) border border-border p-2">
            <View class="w-[180px] gap-0.5">
              {now.files.files.map((file) => (
                <BaseButton
                  onPress={() => chosen.set(file.path)}
                  accessibilityLabel={`${file.path}, ${file.detail}`}
                  accessibilityState={{ selected: file.path === chosen() }}
                  class={`cursor-pointer gap-0.5 rounded-(--radius) px-2 py-1 hover:bg-hover ${
                    file.path === chosen() ? "bg-selected" : ""
                  }`}
                >
                  <Text class="font-mono text-xs text-foreground">{file.path}</Text>
                  <Text class="text-[11px] text-muted-foreground">{file.detail}</Text>
                </BaseButton>
              ))}
            </View>
            <Scroll class="max-h-[320px] flex-1 rounded-(--radius) bg-muted" contentClass="p-3">
              <Text class="select-text font-mono text-xs leading-[18px] text-foreground">
                {open ? (open.body ?? "File contents are unavailable.") : "Choose a file to read it."}
              </Text>
            </Scroll>
          </View>
        );
      }}
      <If when={detail().env.length > 0}>
        <View class="gap-2 rounded-(--radius) bg-secondary p-3">
          <Text class="text-xs font-semibold text-foreground">{detail().keyTitle}</Text>
          <If
            when={detail().keyLine}
            else={
              <If when={detail().editingKey}>
                <KeyFields pane={props.pane} env={detail().env} busy={props.busy} onDirty={props.onDirty} />
              </If>
            }
          >
            {(line) => (
              <View class="flex-row items-center gap-2">
                <Text class="flex-1 text-[13px] text-foreground">{line()}</Text>
                <Button
                  label="Replace"
                  disabled={props.busy}
                  onPress={() => props.pane.act((lease) => SettingsSkills.editKey(lease))}
                />
                <Button
                  label="Clear"
                  disabled={props.busy}
                  onPress={() => props.pane.act((lease) => SettingsSkills.saveKey(lease, null))}
                />
              </View>
            )}
          </If>
        </View>
        <Note text={detail().keyNote} />
      </If>
    </View>
  );
}

/** One masked field per variable; Save sends them all. The values stay in
 * this view, which goes once the key is saved or the row closes. */
function KeyFields(props: { pane: Pane; env: string[]; busy: boolean; onDirty: (dirty: boolean) => void }) {
  const values = signal<Record<string, string>>({});
  const problem = signal<string | null>(null);
  effect(() => props.onDirty(Object.values(values()).some((v) => v.length > 0)));
  cleanup(() => props.onDirty(false));
  const save = () => {
    problem.set(null);
    const typed = props.env.map((name) => ({ name, value: values()[name] ?? "" }));
    props.pane.act((lease) => {
      try {
        SettingsSkills.saveKey(lease, typed);
      } catch (error) {
        problem.set(message(error));
      }
    });
  };
  return (
    <View class="gap-2">
      {/* Kept by name: a new pane state must not recreate a field being typed in. */}
      <Each of={props.env}>
        {(name) => (
          <Field
            label={name()}
            value={values()[name()] ?? ""}
            onChange={(value) => values.update((now) => ({ ...now, [name()]: value }))}
            placeholder={`Paste or type ${name()}`}
            masked
            mono
          />
        )}
      </Each>
      <If when={problem()}>{(text) => <Problem text={text()} />}</If>
      <View class="flex-row justify-end">
        <Button label="Save" variant="primary" disabled={props.busy} onPress={save} />
      </View>
    </View>
  );
}

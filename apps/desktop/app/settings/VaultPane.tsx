// Settings → Vault: logins saved once for every bot on this server. Add or
// edit an entry, reveal its values after confirming (they show until
// hidden, another action, or leaving the Vault), copy one, delete one.
// Typed values live in the editor only and go with it.
import { Clipboard, cleanup, effect, signal, Text, View } from "nsh";
import { SettingsVault, type VaultEditor, type VaultRow, type VaultState } from "else-native";
import { type Scope, useScope } from "else-native/scope";
import { Button, IconButton } from "../ui/Button";
import { confirm } from "../ui/Dialog";
import { AlertDialog } from "nsh/base";
import { Field } from "../ui/Field";
import { Note, Problem } from "../ui/Text";
import { Outcome, PageHeading, SearchField } from "./Kit";
import type { PaneProps } from "./sections";

const LOADING: VaultState = {
  loaded: false,
  total: 0,
  rows: [],
  count: "",
  editor: null,
  busy: false,
  notice: null,
  problem: null,
};

type Pane = Scope<number, VaultState>;

export function VaultPane(props: PaneProps) {
  const pane: Pane = useScope(
    () => SettingsVault.open(),
    (lease) => SettingsVault.state(lease),
    (lease) => SettingsVault.close(lease),
    LOADING,
  );
  const query = signal("");
  const state = () => pane.state();
  const reveal = async (row: VaultRow) => {
    const { action } = await AlertDialog.show({
      title: `Reveal ${row.name}?`,
      description: "The saved values will be visible on this screen until you hide them or leave the Vault.",
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "go", label: "Reveal values" },
      ],
    });
    if (action === "go") pane.act((lease) => SettingsVault.reveal(lease, row.name));
  };
  const remove = async (row: VaultRow) => {
    const go = await confirm(
      `Delete ${row.name} for every bot?`,
      "Every bot will lose access to this entry. This cannot be undone.",
      "Delete for all bots",
    );
    if (go) pane.act((lease) => SettingsVault.delete(lease, row.name));
  };
  return (
    <View class="flex-1 gap-5" testID="vault-pane">
      <PageHeading
        title="Vault"
        description="Save once. Every bot on this server can use these credentials."
        actions={
          <>
            <Button
              label="Refresh"
              icon="refresh-cw"
              size="sm"
              disabled={state().busy}
              onPress={() => pane.act((lease) => SettingsVault.refresh(lease))}
            />
            <Button
              label="Add entry"
              icon="plus"
              size="sm"
              variant="primary"
              disabled={state().busy || !!state().editor}
              onPress={() => pane.act((lease) => SettingsVault.edit(lease, null))}
            />
          </>
        }
      />
      <If when={state().editor}>
        {(editor) => <Editor pane={pane} editor={editor()} problem={state().problem} onDirty={props.onDirty} />}
      </If>
      <If when={!state().editor}>
        <Outcome notice={state().notice} problem={pane.failed() ?? state().problem} />
      </If>
      {() => {
        const now = state();
        if (!now.loaded) return <Note text={now.problem ? "Could not load the Vault. Try Refresh." : "Loading Vault…"} />;
        if (now.total === 0) return <Note text="No saved entries. Add a login or save one when a bot asks." />;
        return null;
      }}
      <If when={state().loaded && state().total > 0}>
        <SearchField
          label="Search by title, slug, website or field"
          value={query()}
          onChange={(value) => {
            query.set(value);
            pane.act((lease) => SettingsVault.setQuery(lease, value));
          }}
        />
        <View>
          <View class="border-b border-border pb-2">
            <Text class="text-xs text-muted-foreground">{state().count}</Text>
          </View>
          <If
            when={state().rows.length > 0}
            else={<Note text="No matching entries. Try a title, slug, website or field name." />}
          >
            {state().rows.map((row) => (
              <VaultLine
                row={row}
                busy={state().busy}
                onEdit={() => pane.act((lease) => SettingsVault.edit(lease, row.name))}
                onReveal={() => (row.revealed ? pane.act((lease) => SettingsVault.hide(lease)) : reveal(row))}
                onDelete={() => remove(row)}
              />
            ))}
          </If>
        </View>
      </If>
    </View>
  );
}

function VaultLine(props: {
  row: VaultRow;
  busy: boolean;
  onEdit: () => void;
  onReveal: () => void;
  onDelete: () => void;
}) {
  const row = () => props.row;
  const copied = signal<string | null>(null);
  let reset: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(reset));
  const copy = (name: string, value: string) => {
    Clipboard.writeText(value);
    copied.set(name);
    clearTimeout(reset);
    reset = setTimeout(() => copied.set(null), 2000);
  };
  return (
    <View class="border-b border-border">
      <View class="flex-row items-center gap-3 py-1.5">
        <Text class="max-w-[260px] text-[13px] font-medium text-foreground line-clamp-1">
          {row().title}
        </Text>
        <Text class="flex-1 text-xs text-muted-foreground line-clamp-1">
          {row().detail}
        </Text>
        <Text class="text-xs text-muted-foreground">{row().revealing ? "Revealing…" : row().lastUsed}</Text>
        <View class="flex-row items-center gap-1">
          <IconButton icon="pencil" size="sm" label={`Edit ${row().name}`} disabled={props.busy} onPress={props.onEdit} />
          <IconButton
            icon={row().revealed ? "eye-off" : "eye"}
            size="sm"
            label={`${row().revealed ? "Hide" : "Reveal"} ${row().name}`}
            disabled={props.busy}
            onPress={props.onReveal}
          />
          <View class="mx-1 h-4 w-px bg-border" />
          <IconButton
            icon="trash"
            size="sm"
            tone="destructive"
            label={`Delete ${row().name}`}
            disabled={props.busy}
            onPress={props.onDelete}
          />
        </View>
      </View>
      <If when={row().revealed}>
        {(values) => (
          <View>
            <If when={row().updated}>
              {(updated) => (
                <View class="pb-2">
                  <Note text={updated()} />
                </View>
              )}
            </If>
            {values().map((field) => (
              <View class="gap-1 pb-2">
                <Text class="text-xs text-foreground">{field.name}</Text>
                <View class="flex-row items-center gap-2">
                  <Text class="flex-1 select-text text-[13px] text-foreground">{field.value}</Text>
                  <Button
                    label={copied() === field.name ? "Copied" : "Copy"}
                    icon={copied() === field.name ? "check" : "copy"}
                    size="sm"
                    variant="ghost"
                    accessibilityLabel={`Copy ${field.name}`}
                    onPress={() => copy(field.name, field.value)}
                  />
                </View>
              </View>
            ))}
          </View>
        )}
      </If>
    </View>
  );
}

type Row = { key: number; name: string; value: string; stored: boolean };

/** The entry editor. Its values stay in this view and go when it closes. */
function Editor(props: { pane: Pane; editor: VaultEditor; problem?: string | null; onDirty: (dirty: boolean) => void }) {
  const first = props.editor;
  let next = 0;
  const name = signal(first.name);
  const description = signal(first.description);
  const website = signal(first.website);
  const rows = signal<Row[]>(first.fields.map((f) => ({ key: next++, name: f.name, value: "", stored: f.stored })));
  effect(() =>
    props.onDirty(
      rows().some((r) => r.value.length > 0) ||
        name() !== first.name ||
        description() !== first.description ||
        website() !== first.website,
    ),
  );
  cleanup(() => props.onDirty(false));
  const edit = (key: number, change: Partial<Row>) =>
    rows.update((now) => now.map((r) => (r.key === key ? { ...r, ...change } : r)));
  const save = () =>
    props.pane.act((lease) =>
      SettingsVault.save(
        lease,
        name(),
        description(),
        website(),
        rows().map((r) => ({ name: r.name, value: r.value })),
      ).catch(() => false),
    );
  const saving = () => props.editor.saving;
  const short = () => rows().some((r) => r.value.length > 0 && r.value.length < 4);
  return (
    <View class="gap-3 rounded-(--radius-lg) border border-border p-4">
      <Text class="text-[13px] font-semibold text-foreground">{props.editor.title}</Text>
      <If
        when={props.editor.editing}
        else={
          <Field
            label="Slug. Bots reference this name, so it cannot change."
            value={name()}
            onChange={name.set}
            placeholder="Stable slug, such as x_login"
            mono
            autoFocus
          />
        }
      >
        <View class="gap-1.5">
          <Text class="text-xs font-medium text-muted-foreground">Slug. Bots reference this name, so it cannot change.</Text>
          <Text class="font-mono text-[13px] text-foreground">{first.name}</Text>
        </View>
      </If>
      <Field label="Description" value={description()} onChange={description.set} placeholder="Description, such as X, @username" />
      <Field label="Website host" value={website()} onChange={website.set} placeholder="Website host, such as x.com" />
      <View class="gap-2">
        {rows().map((row) => (
          <View class="flex-row items-end gap-2">
            <View class="w-[180px]">
              <Field
                label="Field name"
                value={row.name}
                onChange={(value) => edit(row.key, { name: value })}
                placeholder="FIELD_NAME"
                mono
              />
            </View>
            <View class="flex-1">
              <Field
                label={`${row.name || "Field"} value`}
                value={row.value}
                onChange={(value) => edit(row.key, { value })}
                placeholder={row.stored ? "Leave blank to keep saved value" : "Paste or type the value"}
                masked
              />
            </View>
            <Button
              label="Remove field"
              size="sm"
              variant="ghost"
              disabled={rows().length <= 1}
              onPress={() => rows.update((now) => now.filter((r) => r.key !== row.key))}
            />
          </View>
        ))}
        <View class="flex-row">
          <Button
            label="Add field"
            icon="plus"
            size="sm"
            variant="ghost"
            onPress={() => rows.update((now) => [...now, { key: next++, name: "", value: "", stored: false }])}
          />
        </View>
        <If when={short()}>
          <Note text="Values shorter than 4 bytes cannot be redacted from command or job output." />
        </If>
      </View>
      <If when={props.problem}>{(text) => <Problem text={text()} />}</If>
      <View class="flex-row justify-end gap-2">
        <Button
          label="Cancel"
          variant="ghost"
          disabled={saving()}
          onPress={() => props.pane.act((lease) => SettingsVault.cancel(lease))}
        />
        <Button label={props.editor.saveLabel} variant="primary" disabled={saving()} onPress={save} />
      </View>
    </View>
  );
}

// The Settings sheet's "Server" pane: the servers saved on this desktop in
// rail order, each with its health, and what to do with each: rename it,
// edit its connection, change its icon, move it, remove it, or add
// another. The Settings sheet (another component) lays the pane out; this
// is the pane alone.
import { signal, Text, View } from "nsh";
import { type ServerEntry, Servers } from "else-native";
import { ServerIcon } from "../components/ServerIcon";
import {
  detail,
  openServer,
  openServerDialog,
  removeServer,
  servers,
  shiftServer,
} from "../servers";
import { Button, IconButton } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Note, SectionLabel } from "../ui/Text";
import { ServerFields, serverForm } from "./ServerEditor";

/** The pane. `onClose` closes the sheet, as opening a server does. */
export function ServerPane(props: { onClose?: () => void }) {
  // The server whose row is being edited in place, or "add".
  const editing = signal<string | null>(null);
  return (
    <View class="gap-4" testID="server-pane">
      <View class="gap-1">
        <Text role="header" class="text-[15px] font-semibold text-foreground">
          Servers
        </Text>
        <Note text="The servers this desktop connects to. Each is checked every 30 seconds; the one in use stays connected while you switch." />
      </View>
      <View class="gap-1">
        <SectionLabel text="Saved servers" />
        <View class="overflow-hidden rounded-(--radius-lg) border border-border">
          <Each of={servers()} key={(entry) => entry.id}>
            {(entry, at) => (
              <ServerRow
                entry={entry()}
                at={at()}
                count={servers().length}
                editing={editing() === entry().id}
                onEdit={(open) => editing.set(open ? entry().id : null)}
                onOpen={() => {
                  openServer(entry().id);
                  props.onClose?.();
                }}
              />
            )}
          </Each>
        </View>
      </View>
      <If
        when={editing() === "add"}
        else={
          <View class="flex-row">
            <Button label="Add a server" icon="plus" onPress={() => editing.set("add")} testID="pane-add" />
          </View>
        }
      >
        <InlineEditor server={null} onDone={() => editing.set(null)} />
      </If>
    </View>
  );
}

function ServerRow(props: {
  entry: ServerEntry;
  at: number;
  count: number;
  editing: boolean;
  onEdit: (open: boolean) => void;
  onOpen: () => void;
}) {
  const entry = () => props.entry;
  const renaming = signal(false);
  const name = signal(entry().name);
  const rename = () => {
    renaming.set(false);
    if (name().trim() && name() !== entry().name) {
      Servers.rename(entry().id, name()).catch(alertProblem("Couldn't rename the server"));
    }
  };
  return (
    <View class={`border-b border-border px-3 py-2.5 ${props.at + 1 === props.count ? "border-b-0" : ""}`}>
      <View class="flex-row items-center gap-3">
        <ServerIcon face={entry().icon} size={32} />
        <View class="flex-1 gap-0.5">
          <If
            when={renaming()}
            else={
              <View class="flex-row items-center gap-2">
                <Text class="text-[13px] font-medium text-foreground">{entry().name}</Text>
                <If when={entry().active}>
                  <View class="rounded-full bg-secondary px-1.5 py-px">
                    <Text class="text-[10px] font-medium text-muted-foreground">In use</Text>
                  </View>
                </If>
              </View>
            }
          >
            <Field label="Name" value={name()} onChange={name.set} onSubmit={rename} autoFocus />
          </If>
          <Text class="text-xs text-muted-foreground">{`${entry().host} · ${detail(entry())}`}</Text>
          <If when={entry().problem}>{(why) => <Text class="line-clamp-2 text-xs text-destructive">{why()}</Text>}</If>
        </View>
        <If when={!entry().active}>
          <Button label="Open" size="sm" onPress={props.onOpen} />
        </If>
        <IconButton icon="pencil" label={`Rename ${entry().name}`} onPress={() => (renaming() ? rename() : renaming.set(true))} />
        <IconButton icon="arrow-up" label="Move up" disabled={props.at === 0} onPress={() => shiftServer(entry().id, -1)} />
        <IconButton icon="chevron-down" label="Move down" disabled={props.at + 1 >= props.count} onPress={() => shiftServer(entry().id, 1)} />
      </View>
      <View class="mt-2 flex-row gap-2 pl-11">
        <Button label="Edit connection…" size="sm" variant="ghost" onPress={() => props.onEdit(!props.editing)} />
        <Button label="Change icon…" size="sm" variant="ghost" onPress={() => openServerDialog({ kind: "icon", server: entry().id })} />
        <Button label="Check now" size="sm" variant="ghost" onPress={() => Servers.recheck(entry().id).catch(() => {})} />
        <View class="flex-1" />
        <Button label="Remove…" size="sm" variant="quiet-destructive" onPress={() => removeServer(entry())} />
      </View>
      <If when={props.editing}>
        <View class="mt-3 pl-11">
          <InlineEditor server={entry().id} onDone={() => props.onEdit(false)} />
        </View>
      </If>
    </View>
  );
}

/** The connection form in place, for a saved server or a new one. */
function InlineEditor(props: { server: string | null; onDone: () => void }) {
  const form = serverForm(props.server, props.onDone);
  return (
    <View class="gap-3 rounded-(--radius-lg) border border-border p-3">
      <ServerFields form={form} />
      <View class="flex-row justify-end gap-2">
        <Button label="Cancel" variant="ghost" size="sm" onPress={props.onDone} />
        <Button
          label={form.checking() ? "Checking…" : props.server ? "Save" : "Add server"}
          variant="primary"
          size="sm"
          disabled={!form.ready()}
          onPress={form.submit}
        />
      </View>
    </View>
  );
}

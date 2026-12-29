// The Settings sheet's "Server" pane: the servers saved on this desktop in
// rail order, each with its health, and what to do with each: rename it,
// edit its connection, change its icon, move it, remove it, or add
// another; and its updates: the version it runs, a release available or
// installing, why one waits, and Update. Adding or editing a connection
// opens GPUI's editor page in the pane (`serverPage`), and a status link
// the server's update page. The Settings sheet (another component) lays
// the pane out; this is the pane alone.
import { cleanup, computed, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { type ServerEntry, Servers } from "else-native";
import { type RowFact, Updates } from "else-native-desktop";
import { ServerIcon } from "../components/ServerIcon";
import {
  detail,
  openServer,
  openServerDialog,
  openServerPage,
  removeServer,
  serverPage,
  serverRow,
  servers,
  shiftServer,
  updateAll,
  updateServer,
} from "../servers";
import { Button, IconButton } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { SectionLabel } from "../ui/Text";
import { PageHeading } from "./Kit";
import { ServerEditorPage } from "./ServerEditor";
import { UpdatesPane } from "./UpdatesPane";

/** The pane. Opening a server closes the sheet (`openServer`). */
export function ServerPane(props: { onDirty: (dirty: boolean) => void }) {
  // Leaving the pane goes back to the list for next time.
  cleanup(() => openServerPage({ kind: "list" }));
  const back = () => openServerPage({ kind: "list" });
  return (
    <View>
      {() => {
        const page = serverPage();
        if (page.kind === "list") return <ServerList />;
        if (page.kind === "update") return untracked(() => <ServerUpdatePage server={page.server} onDone={back} />);
        return (
          <ServerEditorPage server={page.kind === "edit" ? page.server : null} onDone={back} onDirty={props.onDirty} />
        );
      }}
    </View>
  );
}

/** One server's Updates pane, as GPUI's status links open it. */
function ServerUpdatePage(props: { server: string; onDone: () => void }) {
  const entry = servers().find((server) => server.id === props.server);
  if (!entry) {
    props.onDone();
    return null;
  }
  let target: string | null = null;
  try {
    target = Updates.serverTarget(entry.origin);
  } catch {
    props.onDone();
    return null;
  }
  return (
    <View class="min-h-0 flex-1 gap-4" testID="server-update">
      <View class="flex-row">
        <Button label="Back to servers" icon="chevron-left" variant="ghost" size="sm" onPress={props.onDone} />
      </View>
      <UpdatesPane target={target} name={entry.name} />
    </View>
  );
}

function ServerList() {
  // Every row's update state, for "Update all".
  const rows = computed(() => servers().map((entry) => serverRow(entry)));
  const updating = () => rows().some((row) => row.busy);
  return (
    <View class="gap-6" testID="server-pane">
      <PageHeading
        title="Servers"
        description="Manage where your bots run."
        actions={
          <>
            <Button
              label="Check all"
              icon="refresh-cw"
              size="sm"
              onPress={() => {
                for (const entry of servers()) Servers.recheck(entry.id).catch(() => {});
              }}
            />
            <If when={updating() || rows().some((row) => row.canUpdate)}>
              <Button
                label={updating() ? "Updating…" : "Update all"}
                size="sm"
                disabled={updating()}
                onPress={updateAll}
                testID="servers-update-all"
              />
            </If>
            <Button label="Add server" icon="plus" size="sm" onPress={() => openServerPage({ kind: "add" })} testID="pane-add" />
          </>
        }
      />
      <View class="gap-2">
        <SectionLabel text={`Saved connections · ${servers().length}`} />
        <View class="overflow-hidden rounded-(--radius-lg) border border-border">
          <Each of={servers()} key={(entry) => entry.id}>
            {(entry, at) => (
              <ServerRow
                entry={entry()}
                at={at()}
                count={servers().length}
                onOpen={() => openServer(entry().id)}
              />
            )}
          </Each>
        </View>
      </View>
    </View>
  );
}

function ServerRow(props: {
  entry: ServerEntry;
  at: number;
  count: number;
  onOpen: () => void;
}) {
  const entry = () => props.entry;
  const row = computed(() => serverRow(entry()));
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
          <Facts entry={entry()} facts={row().facts} />
          <If when={entry().problem}>{(why) => <Text class="line-clamp-2 text-xs text-destructive">{why()}</Text>}</If>
        </View>
        <If when={!entry().active}>
          <Button label="Open" size="sm" onPress={props.onOpen} />
        </If>
        <If when={row().primary}>
          {(primary) => (
            <Button
              label={primary().label}
              size="sm"
              variant={primary().enabled ? "primary" : "secondary"}
              disabled={!primary().enabled}
              accessibilityLabel={`${primary().label}: ${entry().name}`}
              onPress={() => updateServer(entry(), primary().action)}
              testID="server-update-action"
            />
          )}
        </If>
        <If when={row().updateServer}>
          <Button label="Update server" size="sm" onPress={() => showUpdate(entry())} />
        </If>
        <IconButton icon="pencil" label={`Rename ${entry().name}`} onPress={() => (renaming() ? rename() : renaming.set(true))} />
        <IconButton icon="arrow-up" label="Move up" disabled={props.at === 0} onPress={() => shiftServer(entry().id, -1)} />
        <IconButton icon="chevron-down" label="Move down" disabled={props.at + 1 >= props.count} onPress={() => shiftServer(entry().id, 1)} />
      </View>
      <View class="mt-2 flex-row gap-2 pl-11">
        <Button
          label="Edit connection…"
          size="sm"
          variant="ghost"
          onPress={() => openServerPage({ kind: "edit", server: entry().id })}
        />
        <Button label="Change icon…" size="sm" variant="ghost" onPress={() => openServerDialog({ kind: "icon", server: entry().id })} />
        <Button label="Check now" size="sm" variant="ghost" onPress={() => Servers.recheck(entry().id).catch(() => {})} />
        <View class="flex-1" />
        <Button label="Remove…" size="sm" variant="quiet-destructive" onPress={() => removeServer(entry())} />
      </View>
    </View>
  );
}

/** Opens `entry`'s update page in the pane. */
function showUpdate(entry: ServerEntry) {
  openServerPage({ kind: "update", server: entry.id });
}

const FACT_TONES: Record<string, string> = {
  muted: "text-muted-foreground",
  warning: "text-warning",
  danger: "text-destructive",
  success: "text-success",
};

/** A server's update facts, `·` between them; a link opens its update
 * page. */
function Facts(props: { entry: ServerEntry; facts: RowFact[] }) {
  return (
    <View class="flex-row flex-wrap items-center gap-x-2 gap-y-0.5">
      {/* Kept by place, so a spinner turns on while its server reports. */}
      <Each of={props.facts} key={(_, at) => String(at)}>
      {(fact, at) => (
        <View class="flex-row items-center gap-2">
          <If when={at() > 0}>
            <Text class="text-xs text-faint-foreground">·</Text>
          </If>
          <View class="flex-row items-center gap-1.5">
            <If when={fact().spinner}>
              <View class="animate-spin">
                <Icon name="loader-circle" tone="muted" size="xs" />
              </View>
            </If>
            <If when={fact().done}>
              <Icon name="check" tone="success" size="xs" />
            </If>
            <If
              when={fact().details}
              else={<Text class={`text-xs ${FACT_TONES[fact().tone] ?? "text-muted-foreground"}`}>{fact().text}</Text>}
            >
              <BaseButton
                onPress={() => showUpdate(props.entry)}
                accessibilityLabel={`${fact().text} Show update details for ${props.entry.name}`}
                class="cursor-pointer"
              >
                <Text class={`text-xs ${FACT_TONES[fact().tone] ?? "text-muted-foreground"} hover:text-foreground`}>
                  {fact().text}
                </Text>
              </BaseButton>
            </If>
          </View>
        </View>
      )}
      </Each>
    </View>
  );
}

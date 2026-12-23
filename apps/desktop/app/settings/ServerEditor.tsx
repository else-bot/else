// Settings › Servers' editor, as GPUI's: Add server, or Edit server for a
// saved one. Its name, where its bots run (this machine's server or a
// remote one), and the address and owner key, checked against the server
// before anything is saved. While the check runs the page stays; leaving
// it then saves nothing.
import { cleanup, computed, effect, type JSX, signal, Text, View } from "nsh";
import { Servers } from "else-native";
import { message } from "else-native/scope";
import { hasDrafts } from "../drafts";
import { launch, localCard, startLocal } from "../local";
import { servers } from "../servers";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import { Segments } from "../ui/Segments";
import { PageHeading } from "./Kit";
import { initialLocation, type Location } from "./serverLocation";

/** Where the form is. */
type Step = { kind: "editing" } | { kind: "checking" } | { kind: "failed"; message: string };

/** The form's fields and its save. */
function serverForm(server: string | null, done: () => void) {
  const entry = server ? servers().find((s) => s.id === server) : undefined;
  let open = true;
  cleanup(() => {
    open = false;
  });
  const name = signal(entry?.name ?? "");
  const address = signal(entry?.origin ?? "");
  const key = signal("");
  const step = signal<Step>({ kind: "editing" });
  const checking = computed(() => step().kind === "checking");
  const ready = computed(
    () => address().trim() !== "" && (server !== null || key().trim() !== "") && !checking(),
  );
  const problem = computed(() => {
    const now = step();
    return now.kind === "failed" ? now.message : null;
  });

  async function submit() {
    if (!ready()) return;
    // What was checked is what is saved, whatever is typed meanwhile.
    const [n, a, k] = [name(), address(), key()];
    step.set({ kind: "checking" });
    try {
      if (server) await Servers.edit(server, n, a, k, entry ? hasDrafts(entry.origin) : false);
      else await Servers.add(a, k, n);
      if (!open) return;
      step.set({ kind: "editing" });
      done();
    } catch (error) {
      if (open) step.set({ kind: "failed", message: message(error) });
    }
  }

  const changed = computed(
    () => name() !== (entry?.name ?? "") || address() !== (entry?.origin ?? "") || key() !== "",
  );

  return { name, address, key, checking, ready, problem, submit, changed, editing: server !== null, host: entry?.host ?? null };
}

/** Add a server (`server` null) or edit a saved one; `onDone` goes back to
 * the list. */
export function ServerEditorPage(props: { server: string | null; onDone: () => void; onDirty: (dirty: boolean) => void }) {
  const form = serverForm(props.server, props.onDone);
  // Typed and unsaved: leaving Settings or this page asks first.
  effect(() => props.onDirty(form.changed()));
  cleanup(() => props.onDirty(false));
  const local = launch.local;
  // As in GPUI: adding starts on this machine's server when there is one,
  // and editing starts where the saved server is.
  const location = signal<Location>(initialLocation(local?.address ?? null, form.editing ? form.host : null));
  return (
    <View testID="server-editor">
      <View class="flex-row">
        <Button label="Back to servers" icon="chevron-left" variant="ghost" size="sm" onPress={props.onDone} />
      </View>
      <View class="pt-4 pb-6">
        <PageHeading
          title={form.editing ? "Edit server" : "Add server"}
          description="Test the connection before saving it."
        />
      </View>
      <SettingsRow label="Name" hint="A name for this connection">
        <Field label="Server name" bare value={form.name()} onChange={form.name.set} testID="server-name" />
      </SettingsRow>
      <SettingsRow label="Run bots on" hint="Choose a location">
        <Segments
          label="Run bots on"
          grow
          value={location()}
          onChange={location.set}
          items={[
            ...(local ? [{ value: "local" as const, label: "This machine" }] : []),
            { value: "remote" as const, label: "Remote server" },
          ]}
        />
      </SettingsRow>
      <If
        when={location() === "local" ? local : null}
        else={
          <>
            <SettingsRow label="Server address" hint="HTTPS, Tailscale IP, or a local SSH tunnel">
              <Field
                label="Server address"
                bare
                value={form.address()}
                onChange={form.address.set}
                onSubmit={form.submit}
                placeholder="https://else.example.com"
                testID="server-address"
              />
            </SettingsRow>
            <SettingsRow label="Owner key" hint="From your remote server">
              <Field
                label="Owner key"
                bare
                value={form.key()}
                onChange={form.key.set}
                onSubmit={form.submit}
                placeholder={form.editing ? "Unchanged" : "Paste your owner key"}
                help={
                  form.editing
                    ? "Leave it empty to keep the saved key."
                    : "On your server, open ~/.else/data/owner-token."
                }
                masked
                testID="server-key"
              />
            </SettingsRow>
          </>
        }
      >
        {(here) => (
          <>
            <SettingsRow label="Server address" hint="Local connection">
              <Text class="font-mono text-sm text-foreground">{here().address}</Text>
            </SettingsRow>
            <SettingsRow label="Owner key" hint="On this device">
              <View class="flex-row items-center gap-3">
                <Text class="flex-1 font-mono text-sm text-foreground">
                  {localCard().key === "loaded" ? "••••••••••••" : localCard().key === "unreadable" ? "Cannot be read" : "Not found"}
                </Text>
                <If when={localCard().key === "loaded"}>
                  <Text class="text-xs text-muted-foreground">Loaded</Text>
                </If>
              </View>
            </SettingsRow>
          </>
        )}
      </If>
      <If when={location() === "local" ? localCard().problem : form.problem()}>
        {(why) => (
          <View class="mt-4 gap-1 rounded-(--radius) border border-destructive/40 p-3">
            <Text class="text-[13px] font-medium text-destructive">Could not connect</Text>
            <Text class="text-xs text-muted-foreground">{why()}</Text>
          </View>
        )}
      </If>
      <View class="flex-row justify-end pt-5">
        <If
          when={location() === "local" ? local : null}
          else={
            <Button
              label={form.checking() ? "Connecting…" : "Test and save"}
              shortcut={form.checking() ? undefined : "enter"}
              variant="primary"
              disabled={!form.ready()}
              onPress={form.submit}
              testID="server-save"
            />
          }
        >
          {(here) => (
            // In use already: Done, as in GPUI.
            <If
              when={servers().some((entry) => entry.active && entry.host === here().address) && !localCard().phase}
              else={
                <Button
                  label={localCard().phase ? "Connecting…" : here().managed ? "Start local server" : "Connect locally"}
                  variant="primary"
                  disabled={!!localCard().phase}
                  onPress={() => {
                    startLocal();
                  }}
                />
              }
            >
              <Button label="Done" onPress={props.onDone} />
            </If>
          )}
        </If>
      </View>
    </View>
  );
}

/** A setting's label and hint on the left, its control on the right, over
 * a hairline, as GPUI's `settings_row`. */
function SettingsRow(props: { label: string; hint: string; children: JSX.Element }) {
  return (
    <View class="flex-row items-center border-t border-border py-5">
      <View class="w-[43%] gap-1 pr-6">
        <Text class="text-sm text-foreground">{props.label}</Text>
        <Text class="text-xs text-muted-foreground">{props.hint}</Text>
      </View>
      <View class="min-w-0 flex-1">{props.children}</View>
    </View>
  );
}

// Add a server, or Edit connection…: a saved server's name, address and
// owner key, checked against the server before anything is saved. While
// the check runs the form stays; closing it then saves nothing.
import { cleanup, computed, signal, View } from "nsh";
import { Servers } from "else-native";
import { message } from "else-native/scope";
import { servers } from "../servers";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";

/** Where the form is. */
type Step = { kind: "editing" } | { kind: "checking" } | { kind: "failed"; message: string };

/** The form's fields and its save, for a dialog or the Settings pane. */
export function serverForm(server: string | null, done: () => void) {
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
      if (server) await Servers.edit(server, n, a, k);
      else await Servers.add(a, k, n);
      if (!open) return;
      step.set({ kind: "editing" });
      done();
    } catch (error) {
      if (open) step.set({ kind: "failed", message: message(error) });
    }
  }

  return { name, address, key, checking, ready, problem, submit, editing: server !== null };
}

/** The form's fields. */
export function ServerFields(props: { form: ReturnType<typeof serverForm> }) {
  const form = props.form;
  return (
    <View class="gap-3">
      <Field
        label="Name"
        value={form.name()}
        onChange={form.name.set}
        placeholder="From the address"
        testID="server-name"
      />
      <Field
        label="Address"
        value={form.address()}
        onChange={form.address.set}
        onSubmit={form.submit}
        placeholder="https://else.example.com or 100.93.170.39:7878"
        mono
        testID="server-address"
      />
      <Field
        label="Owner key"
        value={form.key()}
        onChange={form.key.set}
        onSubmit={form.submit}
        placeholder={form.editing ? "Unchanged" : "From ~/.else/data/owner-token"}
        help={form.editing ? "Leave it empty to keep the saved key." : "It stays on this computer and goes only to this server."}
        error={form.problem()}
        masked
        mono
        testID="server-key"
      />
    </View>
  );
}

/** Add a server, or edit one (`server`), in a dialog. */
export function ServerEditor(props: { server: string | null; onClose: () => void }) {
  const form = serverForm(props.server, props.onClose);
  return (
    <Dialog
      open
      onOpenChange={(open) => open || props.onClose()}
      title={props.server ? "Edit connection" : "Add a server"}
      description={
        props.server
          ? "The address and key are checked against the server before they are saved."
          : "Connect to another else.bot server. It joins the rail; the one in use stays connected until you switch."
      }
      testID="server-editor"
      footer={
        <>
          <Button label="Cancel" variant="ghost" onPress={props.onClose} />
          <Button
            label={form.checking() ? "Checking…" : props.server ? "Save" : "Add server"}
            variant="primary"
            disabled={!form.ready()}
            onPress={form.submit}
            testID="server-save"
          />
        </>
      }
    >
      <ServerFields form={form} />
    </Dialog>
  );
}

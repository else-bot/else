// Settings › Backups: the remote destination (an S3 bucket) with its test,
// the remote schedule and retention, Back up now, the local daily schedule
// and both histories, read every 10 seconds (2 while a backup runs). The
// Settings sheet (another component) lays the pane out; this is the pane
// alone. The drafts, their saves and the wording are Rust's
// (`BackupsPane`); the secret never comes back to TSX.
import { computed, signal, Text, View } from "nsh";
import { BackupsPane as Pane, type BackupsState, type DestinationForm, type LocalPane, type Run } from "else-native";
import { useScope } from "else-native/scope";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { Segments } from "../ui/Segments";
import { Switch } from "../ui/Switch";
import { Note, SectionLabel } from "../ui/Text";
import { DraftField, Figure, PaneHeading, RequestProblem, TONE_TEXT } from "./paneKit";

const EMPTY: BackupsState = {
  view: "loading",
  error: null,
  status: "",
  tone: "muted",
  unavailable: null,
  lastError: null,
  running: false,
  canRun: false,
  runLabel: "Back up now",
  hasDestination: false,
  destination: null,
  destinationEndpoint: null,
  enabled: false,
  canToggle: false,
  metrics: [],
  policy: "",
  policyDetail: "",
  estimate: null,
  runs: [],
  editor: "closed",
  destinationForm: null,
  policyForm: null,
  local: null,
  busy: false,
  testing: false,
  saving: false,
  feedback: null,
  problem: null,
  unconfirmed: false,
};

const call = (promise: Promise<void>) => promise.catch(() => {});
const edit = (field: string, value: string) => call(Pane.edit(field, value));

export function BackupsPane() {
  const scope = useScope(() => Pane.open(), (lease) => Pane.state(lease), (lease) => Pane.close(lease), EMPTY);
  const state = (): BackupsState => scope.state();
  const failed = computed(() => scope.failed() ?? (state().view === "failed" ? state().error : null));
  const view = computed(() => (failed() !== null ? "failed" : state().view === "loading" ? "loading" : "ready"));
  return (
    <View class="gap-5" testID="backups-pane">
      <PaneHeading
        title="Backups"
        detail="Copies of every bot’s computer, projects and memory."
        action={
          <If when={state().view === "ready"}>
            <Button
              label={state().runLabel}
              variant="primary"
              size="sm"
              disabled={!state().canRun}
              onPress={() => call(Pane.runNow())}
              testID="backup-now"
            />
          </If>
        }
      />
      {() => {
        // Only the switch between loading, failed and ready rebuilds: the
        // ready pane follows `state()` through its prop, so a keystroke's
        // new state keeps its fields (and their focus).
        switch (view()) {
          case "failed":
            return (
              <View class="items-start gap-2">
                <Text class="text-sm text-warning">{failed() ?? ""}</Text>
                <Button label="Try again" onPress={() => call(Pane.retry())} />
              </View>
            );
          case "loading":
            return <Text class="text-sm text-muted-foreground">Loading backup settings…</Text>;
          default:
            return <Ready state={state()} />;
        }
      }}
    </View>
  );
}

function Ready(props: { state: BackupsState }) {
  const s = () => props.state;
  // What each section shows, so a new state rebuilds a section only when
  // that changes, not on every keystroke in its editor.
  const destination = computed(() =>
    s().destinationForm ? "editor" : s().hasDestination ? "saved" : "none",
  );
  const policyOpen = computed(() => Boolean(s().policyForm));
  return (
    <View class="gap-6">
      <View class="flex-row items-center gap-2">
        <View class={s().running ? "animate-spin" : ""}>
          <Icon
            name={s().running ? "loader-circle" : s().tone === "warning" ? "triangle-alert" : "shield-check"}
            tone={s().tone === "success" ? "success" : s().tone === "warning" ? "warning" : "muted"}
          />
        </View>
        <Text class={`text-[13px] font-medium ${TONE_TEXT[s().tone] ?? "text-foreground"}`}>{s().status}</Text>
      </View>
      <If when={s().error}>{(why) => <Text class="text-xs text-destructive">{`Couldn't refresh backups. ${why()}`}</Text>}</If>
      <If when={s().unavailable}>{(why) => <Text class="text-xs text-warning">{why()}</Text>}</If>
      <If when={s().lastError}>{(why) => <Text class="text-xs text-destructive">{why()}</Text>}</If>
      <If when={s().feedback}>{(text) => <Text class="text-xs text-success">{text()}</Text>}</If>
      <RequestProblem problem={s().problem} unconfirmed={s().unconfirmed} />
      <If when={s().running}>
        <Note text="You can leave settings while this backup runs." />
      </If>

      <View class="gap-3">
        <View class="flex-row items-center gap-3">
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-base font-semibold text-foreground">Remote</Text>
            <Note text="Your workspace, backed up off this server." />
          </View>
          <View class="w-[260px]">
            <Switch
              label="Automatic remote backups"
              checked={s().enabled}
              disabled={!s().canToggle}
              onChange={(enabled) => call(Pane.save(enabled))}
            />
          </View>
        </View>
        <If when={s().editor === "closed"}>
          <View class="flex-row gap-3">
            {s().metrics.map((metric) => (
              <Figure label={metric.label} value={metric.value} detail={metric.detail} />
            ))}
          </View>
        </If>
        {() => {
          if (destination() === "editor") {
            return (
              <DestinationEditor form={s().destinationForm!} busy={s().busy} testing={s().testing} saving={s().saving} />
            );
          }
          if (destination() === "saved") {
            return (
              <View class="flex-row items-center gap-3 rounded-(--radius-lg) border border-border p-3">
                <Icon name="cloud" tone="muted" />
                <View class="min-w-0 flex-1">
                  <Text class="text-[13px] font-medium text-foreground">{s().destination ?? ""}</Text>
                  <Text class="line-clamp-1 text-xs text-muted-foreground">{s().destinationEndpoint ?? ""}</Text>
                </View>
                <Button label="Edit destination" size="sm" disabled={s().busy} onPress={() => call(Pane.editor("destination"))} />
              </View>
            );
          }
          return (
            <View class="items-start gap-2 rounded-(--radius-lg) border border-dashed border-border p-4">
              <Text class="text-[13px] font-medium text-foreground">Connect a backup destination</Text>
              <Note text="Use Cloudflare R2, Amazon S3, or another S3-compatible bucket." />
              <Button
                label="Configure destination"
                variant="primary"
                size="sm"
                disabled={s().busy}
                onPress={() => call(Pane.editor("destination"))}
                testID="configure-destination"
              />
            </View>
          );
        }}
        {() => {
          if (policyOpen()) {
            const form = () => s().policyForm!;
            return (
              <View class="gap-3 rounded-(--radius-lg) border border-border p-4">
                <Text class="text-sm font-medium text-foreground">Schedule & retention</Text>
                <View class="flex-row gap-4">
                  <View class="flex-1">
                    <DraftField
                      label="Remote interval (hours)"
                      value={form().hours}
                      onChange={(value) => edit("hours", value)}
                      help="Use 0 hours for manual backups. Local backups keep their existing schedule."
                    />
                  </View>
                  <View class="flex-1">
                    <DraftField
                      label="Backups to keep"
                      value={form().keep}
                      onChange={(value) => edit("keep", value)}
                      help="Only complete remote backups count. Older copies are removed after a new backup is verified. The last full workspace backup may be kept in addition to this count."
                    />
                  </View>
                </View>
                <If when={form().estimate}>{(text) => <Note text={text()} />}</If>
                <EditorActions saving={s().saving} busy={s().busy} />
              </View>
            );
          }
          return (
            <View class="flex-row items-center gap-3 rounded-(--radius-lg) border border-border p-3">
              <View class="min-w-0 flex-1 gap-1">
                <Text class="text-sm font-medium text-foreground">{s().policy}</Text>
                <Text class="text-xs text-muted-foreground">{s().policyDetail}</Text>
              </View>
              <Button label="Edit policy" size="sm" disabled={s().busy || s().editor !== "closed"} onPress={() => call(Pane.editor("policy"))} />
            </View>
          );
        }}
        <If when={s().estimate}>
          {(estimate) => (
            <View class="gap-1">
              <Figure label={estimate().label} value={estimate().value} detail={estimate().detail} />
              <Note text="Later backups upload only what changed since the previous one. Copies share unchanged data in the bucket." />
            </View>
          )}
        </If>
        <History
          title="Recent remote backups"
          empty="No remote backups yet. Configure a destination, then back up your workspace."
          runs={s().runs}
        />
        <Note text="Backups are encrypted before upload. Keep your installation's recovery key safe." />
      </View>

      <If when={s().local}>{(local) => <Local local={local()} busy={s().busy} saving={s().saving} />}</If>
    </View>
  );
}

function EditorActions(props: { saving: boolean; busy: boolean; test?: { testing: boolean; onTest: () => void } }) {
  return (
    <View class="flex-row justify-end gap-2">
      <Button label="Cancel" variant="ghost" size="sm" disabled={props.busy} onPress={() => call(Pane.editor("closed"))} />
      <If when={props.test}>
        {(test) => (
          <Button
            label={test().testing ? "Testing…" : "Test connection"}
            size="sm"
            disabled={props.busy}
            onPress={test().onTest}
            testID="test-destination"
          />
        )}
      </If>
      <Button
        label={props.saving ? "Saving…" : "Save changes"}
        variant="primary"
        size="sm"
        disabled={props.busy}
        onPress={() => call(Pane.save(null))}
        testID="save-backups"
      />
    </View>
  );
}

function DestinationEditor(props: { form: DestinationForm; busy: boolean; testing: boolean; saving: boolean }) {
  const f = () => props.form;
  const advanced = signal(false);
  // The secret is typed here and sent to Rust; Rust never shows it back.
  const secret = signal("");
  return (
    <View class="gap-4 rounded-(--radius-lg) border border-border p-4" testID="destination-editor">
      <Text class="text-sm font-medium text-foreground">Backup destination</Text>
      <View class="gap-2">
        <Text class="text-xs font-medium text-muted-foreground">Storage service</Text>
        <Segments
          label="Storage service"
          grow
          disabled={props.busy}
          value={f().service}
          onChange={(service) => edit("service", service)}
          items={[
            { value: "r2", label: "Cloudflare R2" },
            { value: "s3", label: "Amazon S3" },
            { value: "compatible", label: "S3 compatible" },
          ]}
        />
      </View>
      <DraftField label="Endpoint URL" value={f().endpoint} onChange={(v) => edit("endpoint", v)} testID="backup-endpoint" />
      <View class="flex-row gap-4">
        <View class="flex-1">
          <DraftField label="Bucket" value={f().bucket} onChange={(v) => edit("bucket", v)} testID="backup-bucket" />
        </View>
        <View class="flex-1">
          <DraftField label="Folder / key prefix" value={f().prefix} onChange={(v) => edit("prefix", v)} />
        </View>
      </View>
      <View class="flex-row gap-4">
        <View class="flex-1">
          <DraftField label="Access key ID" value={f().accessKeyId} onChange={(v) => edit("accessKeyId", v)} testID="backup-access" />
        </View>
        <View class="flex-1">
          <Field
            label="Secret access key"
            value={secret()}
            masked
            placeholder={f().savedSecret ? "Saved on server. Leave blank to keep." : ""}
            onChange={(v) => {
              secret.set(v);
              edit("secret", v);
            }}
            testID="backup-secret"
          />
        </View>
      </View>
      <Note text={f().secretNote} />
      <Note text="Backups share unchanged data between copies. Do not add a bucket rule that expires objects under this prefix: it would delete data newer backups still use." />
      <View class="flex-row">
        <Button
          label={advanced() ? "Hide advanced settings" : "Advanced connection settings"}
          variant="ghost"
          size="sm"
          disabled={props.busy}
          onPress={() => advanced.update((open) => !open)}
        />
      </View>
      <If when={advanced()}>
        <View class="gap-3">
          <DraftField label="Region" value={f().region} onChange={(v) => edit("region", v)} />
          <Switch
            label="Use path-style addressing"
            checked={f().pathStyle}
            disabled={props.busy}
            onChange={(on) => edit("pathStyle", on ? "true" : "false")}
          />
        </View>
      </If>
      <EditorActions
        saving={props.saving}
        busy={props.busy}
        test={{ testing: props.testing, onTest: () => call(Pane.test()) }}
      />
    </View>
  );
}

function History(props: { title: string; empty: string; runs: Run[]; local?: boolean }) {
  return (
    <View class="gap-3">
      <Text class="text-base font-semibold text-foreground">{props.title}</Text>
      <If when={props.runs.length === 0}>
        <Note text={props.empty} />
      </If>
      <If when={props.local && props.runs.length > 0}>
        <View class="flex-row gap-3">
          {["Started", "Size", "Took", "Paused work", "Result"].map((label) => (
            <Text class="flex-1 text-xs text-muted-foreground">{label}</Text>
          ))}
        </View>
      </If>
      {props.runs.map((run) => (
        <View class="gap-1 border-b border-border pb-3">
          <View class="flex-row gap-3">
            <Text class="flex-1 text-xs text-foreground">{run.at}</Text>
            <Text class={`${props.local ? "flex-1" : ""} text-xs text-muted-foreground`}>{run.size}</Text>
            <If when={props.local}>
              <Text class="flex-1 text-xs text-muted-foreground">{run.took ?? "—"}</Text>
              <Text class="flex-1 text-xs text-muted-foreground">{run.paused ?? "—"}</Text>
            </If>
            <Text class={`${props.local ? "flex-1" : ""} text-xs ${TONE_TEXT[run.tone] ?? "text-muted-foreground"}`}>
              {run.result}
            </Text>
          </View>
          <If when={run.error}>{(why) => <Text class="text-xs text-destructive">{why()}</Text>}</If>
        </View>
      ))}
    </View>
  );
}

function Local(props: { local: LocalPane; busy: boolean; saving: boolean }) {
  const l = () => props.local;
  return (
    <View class="gap-3">
      <View class="flex-row items-center justify-between gap-3">
        <Text class="text-base font-semibold text-foreground">On this server</Text>
        <Text class="text-xs text-muted-foreground">{l().clock}</Text>
      </View>
      <View class="flex-row gap-3">
        {l().metrics.map((metric) => (
          <Figure label={metric.label} value={metric.value} detail={metric.detail} />
        ))}
      </View>
      <SectionLabel text="Schedule" />
      <If
        when={l().managed}
        else={
          <View class="gap-3 rounded-(--radius-lg) border border-border p-4">
            <Switch label="Automatic" checked={l().enabled} disabled={props.busy} onChange={(on) => edit("localEnabled", on ? "true" : "false")} />
            <View class="flex-row gap-4">
              <View class="flex-1">
                <DraftField label="Daily time" value={l().time} placeholder="03:00" onChange={(v) => edit("localTime", v)} />
              </View>
              <View class="flex-1">
                <DraftField label="Keep copies" value={l().keep} onChange={(v) => edit("localKeep", v)} />
              </View>
            </View>
            <If when={l().dirty}>
              <View class="flex-row justify-end gap-2">
                <Button label="Cancel" variant="ghost" size="sm" disabled={props.busy} onPress={() => call(Pane.cancelLocal())} />
                <Button
                  label={props.saving ? "Saving…" : "Save changes"}
                  variant="primary"
                  size="sm"
                  disabled={props.busy}
                  onPress={() => call(Pane.saveLocal())}
                />
              </View>
            </If>
          </View>
        }
      >
        <View class="rounded-(--radius-lg) border border-border">
          <View class="flex-row items-start gap-2 border-b border-border p-3">
            <Icon name="shield-check" tone="muted" size="sm" />
            <View class="min-w-0 flex-1">
              <Text class="text-xs text-foreground">
                Locked by <Text class="font-mono text-xs">ELSE_BACKUP_INTERVAL_SECS</Text> on the server.
              </Text>
              <Text class="text-xs text-muted-foreground">Change that variable to edit this schedule.</Text>
            </View>
          </View>
          <LockedRow label="Automatic" value={l().enabled ? "On" : "Off"} />
          <LockedRow label="Daily time" value={l().time} />
          <LockedRow label="Keep copies" value={l().keep} last />
        </View>
      </If>
      <Note text="Times use the server's timezone. A missed backup runs at the next scheduled time. Old copies are removed after a new backup is verified." />
      <History title="Recent local backups" empty="No local backups yet." runs={l().runs} local />
    </View>
  );
}

function LockedRow(props: { label: string; value: string; last?: boolean }) {
  return (
    <View class={`min-h-11 flex-row items-center justify-between px-3 ${props.last ? "" : "border-b border-border"}`}>
      <Text class="text-sm text-foreground">{props.label}</Text>
      <Text class="text-sm font-medium text-muted-foreground">{props.value}</Text>
    </View>
  );
}

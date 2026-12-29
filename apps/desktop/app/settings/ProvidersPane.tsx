// Settings › Providers: how each provider connects on this server, its
// CLI's own login or a gateway (CLIProxyAPI) with a Vault credential, and
// which models its picker shows. A list of providers on the left, the
// chosen one's card on the right. The Settings sheet (another component)
// lays the pane out; this is the pane alone. The drafts and their saves
// are Rust's (`ProvidersPane`).
import { computed, signal, Text, View } from "nsh";
import { type ProviderDetail, ProvidersPane as Pane, type ProvidersState } from "else-native";
import { useScope } from "else-native/scope";
import { Button, IconButton } from "../ui/Button";
import { Field } from "../ui/Field";
import { Select } from "../ui/Select";
import { SectionLabel } from "../ui/Text";
import { DraftField, PaneHeading, TONE_TEXT } from "./paneKit";

const EMPTY: ProvidersState = {
  view: "loading",
  error: null,
  vaultError: null,
  providers: [],
  selected: null,
  detail: null,
};

const MODES = [
  {
    value: "direct",
    label: "Direct CLI login",
    description: "Uses the account the CLI is signed in to on this server.",
  },
  {
    value: "proxy",
    label: "CLIProxyAPI",
    description: "Sends model requests through a proxy with a Vault credential.",
  },
];

export function ProvidersPane() {
  const scope = useScope(() => Pane.open(), (lease) => Pane.state(lease), (lease) => Pane.close(lease), EMPTY);
  const state = (): ProvidersState => scope.state();
  const failed = computed(() => (scope.failed() !== null || state().view === "failed" ? (scope.failed() ?? state().error ?? "") : null));
  const view = computed(() => (failed() !== null ? "failed" : state().view));
  return (
    <View class="gap-5" testID="providers-pane">
      <PaneHeading title="Providers" detail="Choose how each provider connects on this server." />
      {() => {
        // Only the switch between the views rebuilds; the ready view reads
        // `state()` where it is used, so a keystroke's new state keeps the
        // card's fields (and their focus).
        const kind = view();
        if (kind === "failed") {
          return (
            <View class="items-start gap-2">
              <Text class="text-sm text-warning">{failed() ?? ""}</Text>
              <Button label="Retry" onPress={() => Pane.retry().catch(() => {})} />
            </View>
          );
        }
        if (kind === "loading") return <Text class="text-sm text-muted-foreground">Loading provider settings…</Text>;
        if (kind === "empty") return <Text class="text-sm text-muted-foreground">No providers are configured.</Text>;
        return (
          <View class="gap-3">
            <If when={state().vaultError}>{(why) => <Text class="text-sm text-warning">{why()}</Text>}</If>
            <View class="flex-row items-stretch overflow-hidden rounded-(--radius-lg) border border-border">
              <View class="w-[220px] gap-0.5 border-r border-border bg-secondary/40 p-1.5">
                {state().providers.map((row) => (
                  <View
                    role="button"
                    accessibilityLabel={`${row.label}, ${row.route}, ${row.available ? "available" : "unavailable"}${
                      row.dirty ? ", unsaved changes" : ""
                    }`}
                    accessibilityState={{ selected: row.id === state().selected }}
                    onPress={() => Pane.select(row.id).catch(() => {})}
                    testID={`provider-${row.id}`}
                    class={`cursor-pointer flex-row items-center gap-2.5 rounded-(--radius) px-2.5 py-2 hover:bg-hover ${
                      row.id === state().selected ? "bg-selected" : ""
                    }`}
                  >
                    <Monogram label={row.label} />
                    <View class="min-w-0 flex-1">
                      <Text class="text-[13px] font-medium text-foreground">{row.label}</Text>
                      <View class="flex-row items-center gap-1.5">
                        <View class={`size-1.5 rounded-full ${row.available ? "bg-success" : "bg-destructive"}`} />
                        <Text class="line-clamp-1 min-w-0 flex-1 text-xs text-muted-foreground">{row.route}</Text>
                      </View>
                    </View>
                    <If when={row.dirty}>
                      <View class="size-1.5 rounded-full bg-foreground" />
                    </If>
                  </View>
                ))}
              </View>
              {/* One card per provider: it keeps its typed model ID while
                  the state changes and starts empty for another provider. */}
              <Each of={state().detail ? [state().detail!] : []} key={(detail) => detail.id}>
                {(detail) => <Card detail={detail()} />}
              </Each>
            </View>
          </View>
        );
      }}
    </View>
  );
}

function Monogram(props: { label: string }) {
  return (
    <View class="size-7 items-center justify-center rounded-(--radius) bg-background">
      <Text class="text-xs font-semibold text-foreground">{props.label.slice(0, 1).toUpperCase()}</Text>
    </View>
  );
}

function Card(props: { detail: ProviderDetail }) {
  const d = () => props.detail;
  const edit = (what: string, value: string) => Pane.edit(d().id, what, value).catch(() => {});
  const typed = signal("");
  const addTyped = () => {
    const model = typed().trim();
    if (model === "") return;
    edit("add", model);
    typed.set("");
  };
  return (
    <View class="min-w-0 flex-1 gap-5 p-5" testID={`provider-access-${d().id}`}>
      <View class="flex-row items-center gap-3">
        <Monogram label={d().label} />
        <View class="min-w-0 flex-1">
          <Text class="text-sm font-semibold text-foreground">{d().label}</Text>
          <Text class="text-xs text-muted-foreground">{d().savedNote}</Text>
        </View>
        <View class="flex-row items-center gap-1.5 rounded-full border border-border px-2 py-0.5">
          <View class={`size-1.5 rounded-full ${d().available ? "bg-success" : "bg-destructive"}`} />
          <Text class={`text-xs ${d().available ? "text-success" : "text-destructive"}`}>
            {d().available ? "Available" : "Unavailable"}
          </Text>
        </View>
      </View>
      <If when={d().unavailableReason}>{(why) => <Text class="text-xs text-warning">{why()}</Text>}</If>
      <View class="gap-2">
        <SectionLabel text="Connection" />
        <If
          when={d().proxySupported}
          else={<Text class="text-xs text-muted-foreground">This provider uses its CLI login. It can't connect through a proxy.</Text>}
        >
          <View class="flex-row gap-2">
            {MODES.map((mode) => (
              <View
                role="radio"
                accessibilityLabel={`${mode.label}. ${mode.description}`}
                accessibilityState={{ checked: d().mode === mode.value, disabled: d().locked }}
                onPress={d().locked ? undefined : () => edit("mode", mode.value)}
                class={`flex-1 gap-0.5 rounded-(--radius) border p-3 ${d().locked ? "" : "cursor-pointer"} ${
                  d().mode === mode.value ? "border-primary bg-primary/5" : "border-border hover:bg-hover"
                }`}
              >
                <Text class="text-[13px] font-medium text-foreground">{mode.label}</Text>
                <Text class="text-xs text-muted-foreground">{mode.description}</Text>
              </View>
            ))}
          </View>
        </If>
      </View>
      <If when={d().proxySupported && d().mode === "proxy"}>
        <View class="gap-3">
          <SectionLabel text="Proxy" />
          <DraftField
            label="Base URL"
            value={d().url}
            placeholder="http://127.0.0.1:8317"
            help={d().urlHint || null}
            onChange={(url) => edit("url", url)}
            testID="proxy-url"
          />
          <View class="gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">Vault credential</Text>
            <Select
              label="Vault credential"
              testID="vault-credential"
              value={d().credential ?? null}
              placeholder="Choose a Vault variable"
              disabled={d().locked || !d().vaultLoaded || d().credentials.length === 0}
              items={d().credentials.map((choice) => ({ value: choice.value, title: choice.label }))}
              onChange={(value) => edit("credential", value)}
            />
            <If when={d().vaultLoaded && d().credentials.length === 0}>
              <Text class="text-xs text-muted-foreground">Add a credential in Vault to connect this provider.</Text>
            </If>
            <If when={d().credentialMissing}>{(why) => <Text class="text-xs text-warning">{why()}</Text>}</If>
          </View>
          <View class="flex-row items-center gap-3">
            <Button
              label={d().testing ? "Testing…" : "Test connection"}
              size="sm"
              disabled={!d().canTest}
              onPress={() => Pane.test(d().id).catch(() => {})}
            />
          </View>
          <If when={d().test}>
            {(line) => (
              <View class="gap-1">
                <If when={line().title}>
                  {(title) => <Text class={`text-xs font-medium ${TONE_TEXT[line().tone] ?? ""}`}>{title()}</Text>}
                </If>
                <Text class={`text-xs ${line().title ? "text-muted-foreground" : (TONE_TEXT[line().tone] ?? "")}`}>
                  {line().text}
                </Text>
              </View>
            )}
          </If>
          <Text class="text-xs text-muted-foreground">
            The proxy receives this provider's model requests, including any tool results they carry.
          </Text>
        </View>
      </If>
      <View class="gap-2">
        <SectionLabel text="Models in the picker" />
        <If
          when={d().proxySupported && d().mode === "proxy"}
          else={
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{d().listed}</Text>
              <If when={d().proxySupported}>
                <Text class="text-xs text-muted-foreground">Switch to CLIProxyAPI to add models from other families.</Text>
              </If>
            </View>
          }
        >
          <View class="gap-2">
            <If when={d().shownModels.length === 0}>
              <Text class="text-xs text-muted-foreground">No models are shown.</Text>
            </If>
            <View class="flex-row flex-wrap gap-1.5">
              {d().shownModels.map((model) => (
                <View class="flex-row items-center gap-1 rounded-full border border-border py-0.5 pl-2.5 pr-1">
                  <Text class="font-mono text-xs text-foreground">{model}</Text>
                  <IconButton icon="x" size="sm" label={`Remove ${model}`} disabled={d().locked} onPress={() => edit("remove", model)} />
                </View>
              ))}
            </View>
            <View class="flex-row items-end gap-2">
              <View class="min-w-[180px] flex-1">
                <Select
                  label="Add model"
                  testID="add-model"
                  value={null}
                  placeholder="Add a listed model"
                  disabled={d().locked || d().hiddenModels.length === 0}
                  items={d().hiddenModels.map((model) => ({ value: model, title: model }))}
                  onChange={(model) => edit("add", model)}
                />
              </View>
              <View class="flex-1">
                <Field label="Model ID to add" value={typed()} placeholder="Model ID" onChange={typed.set} onSubmit={addTyped} mono />
              </View>
              <Button label="Add" size="md" disabled={d().locked} onPress={addTyped} accessibilityLabel="Add the typed model ID" />
            </View>
            <Text class="text-xs text-muted-foreground">{d().familyNote}</Text>
          </View>
        </If>
      </View>
      <If when={d().status}>
        {(line) => <Text class={`text-xs ${TONE_TEXT[line().tone] ?? "text-muted-foreground"}`}>{line().text}</Text>}
      </If>
      <If when={d().proxySupported}>
        <View class="flex-row justify-end gap-2">
          <If when={d().canReload}>
            <Button label="Reload settings" size="sm" onPress={() => Pane.reload(d().id).catch(() => {})} />
          </If>
          <Button label="Revert" variant="ghost" size="sm" disabled={!d().canRevert} onPress={() => Pane.revert(d().id).catch(() => {})} />
          <Button
            label={d().saveLabel}
            variant="primary"
            size="sm"
            disabled={!d().canSave}
            onPress={() => Pane.save(d().id).catch(() => {})}
            testID="provider-save"
          />
        </View>
      </If>
    </View>
  );
}

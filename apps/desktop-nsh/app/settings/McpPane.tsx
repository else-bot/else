// Settings → MCP: the MCPs installed once for every bot, each with its
// service's favicon, searchable, and removable for all bots.
import { Image, signal, Text, View } from "nsh";
import { type McpRow, type McpState, SettingsMcp } from "else-native";
import { useScope } from "else-native/scope";
import { Button, IconButton } from "../ui/Button";
import { confirm } from "../ui/Dialog";
import { Note } from "../ui/Text";
import { EmptyState, ListHeader, Outcome, PageHeading, SearchField } from "./Kit";
import type { PaneProps } from "./sections";

const LOADING: McpState = { loaded: false, total: 0, rows: [], count: "", removing: false, problem: null };

export function McpPane(props: PaneProps) {
  const pane = useScope(
    () => SettingsMcp.open(),
    (lease) => SettingsMcp.state(lease),
    (lease) => SettingsMcp.close(lease),
    LOADING,
  );
  const query = signal("");
  const state = () => pane.state();
  const remove = async (row: McpRow) => {
    const go = await confirm(
      `Remove ${row.name} for every bot?`,
      "This removes its shared skill, documentation and config. Every bot will lose access to this MCP through the shared library.",
      "Remove for all bots",
    );
    if (go) pane.act((lease) => SettingsMcp.remove(lease, row.id));
  };
  return (
    <View class="flex-1 gap-5" testID="mcp-pane">
      <PageHeading title="MCP" description="Installed once. Available to every bot." />
      {() => {
        const now = state();
        if (pane.failed()) return <Outcome problem={pane.failed()} />;
        if (!now.loaded)
          return (
            <View class="gap-3">
              <Outcome problem={now.problem} />
              <Note text="Loading installed MCPs…" />
            </View>
          );
        if (now.total === 0)
          return (
            <EmptyState
              icon="plug"
              title="No MCPs installed yet"
              detail="Ask a bot to install an MCP."
              action="Ask a bot in chat"
              onAction={props.onClose}
            />
          );
        return null;
      }}
      <If when={state().loaded && state().total > 0}>
        <SearchField
          label="Search installed MCPs"
          value={query()}
          onChange={(value) => {
            query.set(value);
            pane.act((lease) => SettingsMcp.setQuery(lease, value));
          }}
        />
        <If when={state().problem}>
          {(problem) => (
            <View class="flex-row items-center gap-3">
              <View class="flex-1">
                <Outcome problem={problem()} />
              </View>
              <Button
                label="Retry"
                disabled={state().removing}
                onPress={() => pane.act((lease) => SettingsMcp.reload(lease))}
              />
            </View>
          )}
        </If>
        <Note text="Skills, documentation and config are shared by all bots. A signed-in OAuth account serves every bot." />
        <View>
          <ListHeader count={state().count} column="Status" />
          <If
            when={state().rows.length > 0}
            else={
              <View class="gap-2 py-8">
                <Text class="text-[13px] text-foreground">No matching MCPs</Text>
                <Note text="Try a different name or capability." />
              </View>
            }
          >
            {state().rows.map((row) => (
              <McpLine row={row} busy={state().removing} onRemove={() => remove(row)} />
            ))}
          </If>
        </View>
        <Note text="Removing an MCP removes its shared package for every bot." />
      </If>
    </View>
  );
}

function McpLine(props: { row: McpRow; busy: boolean; onRemove: () => void }) {
  const row = () => props.row;
  return (
    <View class="flex-row items-center gap-3 border-b border-border py-4">
      <View class="size-9 items-center justify-center overflow-hidden rounded-(--radius) bg-secondary">
        <If when={row().icon} else={<Text class="text-xs font-semibold text-muted-foreground">{row().initials}</Text>}>
          {(icon) => <Image src={icon()} class="size-5" accessibilityElementsHidden />}
        </If>
      </View>
      <View class="flex-1 gap-1">
        <Text class="text-[13px] font-medium text-foreground">{row().name}</Text>
        <Text class="text-xs text-muted-foreground line-clamp-1">
          {row().description}
        </Text>
        <Text class="text-xs text-muted-foreground">{row().byline}</Text>
      </View>
      <View class="rounded-(--radius) bg-success/12 px-2 py-1">
        <Text class="text-xs text-success">Installed</Text>
      </View>
      <IconButton
        icon="trash"
        tone="destructive"
        label={`Remove ${row().name} for all bots`}
        disabled={props.busy}
        onPress={props.onRemove}
      />
    </View>
  );
}

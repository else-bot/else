// The bot's rules and their history; a version shows what changed, with
// Undo or Restore (`BotRules`).
import { Clipboard, effect, Scroll, Text, View } from "nsh";
import { BotRules, type RulesState, type VersionState } from "else-native";
import { Button } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Note, Problem } from "../ui/Text";
import { AlertDialog } from "nsh/base";
import { useBot } from "./DetailsPanel";
import { divided, Group, LinkRow } from "./Rows";

const NO_RULES: RulesState = { loaded: false, version: 0, markdown: "", rules: [], history: [] };

export function RulesView(props: { bot: string; onVersion: (version: number) => void }) {
  const state = useBot(props.bot, (lease) => BotRules.rules(lease), NO_RULES).state;
  // Open, the rules are seen: their marks clear when the owner comes back.
  effect(() => {
    const now = state();
    if (now.loaded) BotRules.seen(props.bot, now.version).catch(() => {});
  });
  return (
    <Scroll class="flex-1" contentClass="gap-5 p-4">
      {() => {
        const now = state();
        if (!now.loaded) return <Note text="Loading…" />;
        return (
          <View class="gap-5">
            {now.rules.length === 0 ? (
              <Note text="No rules right now." />
            ) : (
              <Group title="Rules" note="Ask the bot in the chat to add, change or remove a rule.">
                <View>
                  {divided(
                    now.rules.map((rule) => (
                      <View class="gap-1 px-3 py-2">
                        <View class="flex-row items-center gap-1.5">
                          <Text class="text-[13px] font-semibold text-foreground">{rule.title}</Text>
                          <If when={rule.fresh}>
                            <View accessibilityLabel="Changed" class="size-1.5 rounded-full bg-primary" />
                          </If>
                        </View>
                        <Text class="select-text text-xs leading-[18px] text-foreground">
                          {rule.body}
                        </Text>
                      </View>
                    )),
                  )}
                </View>
              </Group>
            )}
            <If when={now.rules.length > 0}>
              <View class="flex-row">
                <Button
                  label="Copy Markdown"
                  size="sm"
                  icon="copy"
                  onPress={() => Clipboard.writeText(now.markdown)}
                />
              </View>
            </If>
            <If when={now.history.length > 0}>
              <Group title="History" note="Open a version to see what changed, and to undo or restore it.">
                <View>
                  {divided(
                    now.history.map((version) => (
                      <LinkRow
                        title={version.title}
                        value={version.byline}
                        onPress={() => props.onVersion(version.version)}
                      />
                    )),
                  )}
                </View>
              </Group>
            </If>
          </View>
        );
      }}
    </Scroll>
  );
}

const NO_VERSION: VersionState = {
  found: false,
  title: "",
  byline: "",
  words: null,
  diff: [],
  restore: null,
  request: { busy: false, problem: null },
};

export function VersionView(props: { bot: string; version: number }) {
  const state = useBot(props.bot, (lease) => BotRules.version(lease, props.version), NO_VERSION).state;
  const restore = async () => {
    const offered = state().restore;
    if (!offered) return;
    const { label, target, expected, confirmNote, destructive } = offered;
    const { action } = await AlertDialog.show({
      title: `${label}?`,
      description: confirmNote,
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "restore", label, role: destructive ? "destructive" : undefined },
      ],
    });
    if (action === "restore") {
      await BotRules.restore(props.bot, props.version, target, expected).catch(alertProblem("Couldn't restore"));
    }
  };
  return (
    <Scroll class="flex-1" contentClass="gap-5 p-4">
      {() => {
        const now = state();
        if (!now.found) return <Note text="Loading…" />;
        return (
          <View class="gap-5">
            <View class="gap-1">
              <Text class="text-[13px] font-semibold text-foreground">{now.title}</Text>
              <Text class="text-xs text-muted-foreground">{now.byline}</Text>
              <If when={now.words}>
                {(words) => <Text class="text-xs leading-[18px] text-foreground">{words()}</Text>}
              </If>
            </View>
            <If when={now.diff.length > 0}>
              <Group title="Changes">
                <View class="py-2">
                  {now.diff.map((line) => (
                    <Text
                      class={`select-text px-3 py-px font-mono text-xs leading-[18px] ${
                        line.tone === "add"
                          ? "text-success"
                          : line.tone === "remove"
                            ? "text-destructive"
                            : "text-muted-foreground"
                      }`}
                    >
                      {line.text}
                    </Text>
                  ))}
                </View>
              </Group>
            </If>
            <If when={now.restore}>
              {(offered) => (
                <View class="flex-row">
                  <Button
                    label={offered().label}
                    variant={offered().destructive ? "quiet-destructive" : "secondary"}
                    disabled={now.request.busy}
                    onPress={restore}
                  />
                </View>
              )}
            </If>
            <If when={now.request.problem}>{(problem) => <Problem text={problem()} />}</If>
          </View>
        );
      }}
    </Scroll>
  );
}

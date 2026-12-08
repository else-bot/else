// A bot's rules and their history, as the desktop's rules dialog has them:
// the rules now, each saved version with who changed what, and a version's
// diff with Undo for the newest change or Restore for an older one. Shown
// from the details' read (`Details.rules`), so a rule the bot changes
// updates here too.
import { Scroll, Text, View } from "nsh";
import { AlertDialog, NavPage } from "nsh/base";
import { Details, type RulesState, type VersionState } from "else-native";
import { ActionRow, Card, Footnote, LinkRow, Section, separated } from "../components/Grouped";
import { follow } from "../follow";
import { nav } from "../nav";
import { openDetails } from "./Details";

const NO_RULES: RulesState = { loaded: false, rules: [], history: [] };

export function Rules(props: { bot: string }) {
  const bot = props.bot;
  const state = follow(
    openDetails(bot).then(() => Details.rules(bot)),
    NO_RULES,
    () => NO_RULES,
  );
  return (
    <NavPage title="Rules" headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="py-6">
          {() => {
            const now = state();
            if (!now.loaded) return null;
            return (
              <View class="gap-6">
                {now.rules.length === 0 ? (
                  <Footnote>No rules right now.</Footnote>
                ) : (
                  <Section title="Rules" footer="Ask the bot in the chat to add, change or remove a rule.">
                    <View>
                      {separated(
                        now.rules.map((rule) => (
                          <View class="gap-1 px-4 py-[11px]">
                            <Text class="text-[17px] font-semibold text-foreground">{rule.title}</Text>
                            <Text class="select-text text-[15px] leading-5 text-foreground">{rule.body}</Text>
                          </View>
                        )),
                      )}
                    </View>
                  </Section>
                )}
                <If when={now.history.length > 0}>
                  <Section
                    title="History"
                    footer="Open a version to see what changed, and to undo or restore it."
                  >
                    <View>
                      {separated(
                        now.history.map((version) => (
                          <LinkRow
                            title={version.title}
                            value={version.byline}
                            onPress={() => nav().push({ name: "rules-version", bot, version: version.version })}
                          />
                        )),
                      )}
                    </View>
                  </Section>
                </If>
              </View>
            );
          }}
        </View>
      </Scroll>
    </NavPage>
  );
}

const NO_VERSION: VersionState = {
  found: false,
  title: "",
  byline: "",
  words: null,
  diff: [],
  action: null,
  destructive: false,
  target: 0,
  expected: 0,
  confirmNote: "",
  busy: false,
  problem: null,
};

/** One version: who changed what, its diff, and Undo or Restore. */
export function RulesVersion(props: { bot: string; version: number }) {
  const bot = props.bot;
  const state = follow(
    openDetails(bot).then(() => Details.version(bot, props.version)),
    NO_VERSION,
    () => NO_VERSION,
  );
  const restore = async () => {
    const { action, target, expected, confirmNote } = state();
    if (!action) return;
    const { action: chosen } = await AlertDialog.show({
      title: `${action}?`,
      description: confirmNote,
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "restore", label: action },
      ],
    });
    if (chosen === "restore") await Details.restore(bot, props.version, target, expected);
  };
  return (
    <NavPage title={`v${props.version}`} headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="gap-4 py-6">
          {() => {
            const now = state();
            if (!now.found) return null;
            return (
              <View class="gap-6">
                <Section>
                  <View class="gap-1 px-4 py-[11px]">
                    <Text class="text-[17px] font-semibold text-foreground">{now.title}</Text>
                    <Text class="text-[15px] text-muted-foreground">{now.byline}</Text>
                    <If when={now.words}>
                      {(words) => <Text class="text-[15px] leading-5 text-foreground">{words()}</Text>}
                    </If>
                  </View>
                </Section>
                <If when={now.diff.length > 0}>
                  <Section title="Changes">
                    <View class="py-2">
                      {now.diff.map((line) => (
                        <Text
                          class={`select-text px-4 py-0.5 font-[Menlo] text-[13px] leading-[18px] ${
                            line.tone === "add"
                              ? "text-primary"
                              : line.tone === "remove"
                                ? "text-destructive"
                                : "text-muted-foreground"
                          }`}
                        >
                          {line.text}
                        </Text>
                      ))}
                    </View>
                  </Section>
                </If>
                <If when={now.action}>
                  {(action) => (
                    <Card>
                      <ActionRow
                        title={action()}
                        destructive={state().destructive}
                        enabled={!state().busy}
                        onPress={restore}
                      />
                    </Card>
                  )}
                </If>
              </View>
            );
          }}
          <If when={state().problem}>{(problem) => <Footnote>{problem()}</Footnote>}</If>
        </View>
      </Scroll>
    </NavPage>
  );
}

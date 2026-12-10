// A bot's rules in a dialog, as the GPUI desktop has them: Rules lists each
// rule, History each saved version beside what it changed. The footer says
// how to change a rule (or offers History's one action), copies the
// Markdown and asks the bot to edit. The state is Rust's (`BotRules`).
import { Clipboard, effect, Scroll, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { BotRules, type RulesState, type VersionState } from "else-native";
import { bots } from "else-native/session";
import { keptDraft } from "../drafts";
import { closeDialog, dialog, type DialogRoute, focusComposerAt, type RulesTab } from "../store";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Segments } from "../ui/Segments";
import { useBot } from "./DetailsPanel";
import { ruleSpans } from "./ruleText";

const NO_RULES: RulesState = { loaded: false, version: 0, markdown: "", rules: [], history: [] };

const NO_VERSION: VersionState = {
  found: false,
  title: "",
  byline: "",
  undone: null,
  words: null,
  diff: [],
  restore: null,
  request: { busy: false, problem: null },
};

export function RulesDialog(props: { route: Extract<DialogRoute, { kind: "rules" }> }) {
  const route = props.route;
  const bot = route.bot;
  const tab = signal<RulesTab>(route.tab);
  // The version History shows; the newest until the owner picks one.
  const picked = signal<number | null>(route.version);
  const state = useBot(bot, (lease) => BotRules.rules(lease), NO_RULES).state;
  const name = () => bots().find((item) => item.id === bot)?.name ?? "Bot";
  const close = () => {
    if (untracked(dialog) === route) closeDialog();
  };
  // On Rules, the rules are seen: their marks clear.
  effect(() => {
    const now = state();
    if (now.loaded && tab() === "rules") BotRules.seen(bot, now.version).catch(() => {});
  });
  // A bot deleted meanwhile takes its dialog with it.
  effect(() => {
    if (!bots().some((item) => item.id === bot)) untracked(close);
  });
  const shown = () => picked() ?? state().history[0]?.version ?? null;
  const askToEdit = () => {
    const text = "Change your rules: ";
    keptDraft(bot).set(text);
    close();
    focusComposerAt(text.length);
  };
  return (
    <Dialog
      open
      xl
      testID="rules-dialog"
      title={`${name()} rules`}
      onOpenChange={(open) => !open && close()}
      footer={
        <View class="flex-1 flex-row items-center gap-2 border-t border-border pt-3">
          <View class="flex-1">
            {() => (tab() === "history" ? <HistoryHint bot={bot} version={shown()} name={name()} /> : <Hint name={name()} />)}
          </View>
          <Button label="Copy markdown" icon="copy" onPress={() => Clipboard.writeText(state().markdown)} />
          <Button
            label="Ask to edit"
            variant="primary"
            accessibilityLabel={`Ask ${name()} to edit a rule`}
            onPress={askToEdit}
          />
        </View>
      }
    >
      <View class="gap-4">
        <Segments
          label="Rules or history"
          value={tab()}
          onChange={tab.set}
          items={[
            { value: "rules", label: "Rules", testID: "rules-tab" },
            { value: "history", label: "History", testID: "history-tab" },
          ]}
        />
        {() => {
          const now = state();
          if (!now.loaded) return <Quiet text="Loading…" />;
          return tab() === "rules" ? (
            <RulesBody state={now} />
          ) : (
            <HistoryBody bot={bot} state={now} shown={shown()} onPick={picked.set} />
          );
        }}
      </View>
    </Dialog>
  );
}

function Quiet(props: { text: string }) {
  return <Text class="text-[13px] text-muted-foreground">{props.text}</Text>;
}

function Hint(props: { name: string }) {
  return <Text class="text-xs text-muted-foreground">{`To change a rule, tell ${props.name} in chat.`}</Text>;
}

function RulesBody(props: { state: RulesState }) {
  if (props.state.rules.length === 0) return <Quiet text="No rules right now. Earlier versions are in History." />;
  return (
    <Scroll class="max-h-[380px] min-h-[120px]" contentClass="gap-2">
      {props.state.rules.map((rule) => (
        <View class="gap-1 rounded-(--radius) bg-secondary/50 px-3 py-2.5">
          <View class="flex-row items-center gap-1.5">
            <If when={rule.fresh}>
              <View accessibilityLabel="Changed" class="size-1.5 rounded-full bg-primary" />
            </If>
            <Text class="text-sm font-semibold text-foreground">{rule.title}</Text>
          </View>
          {rule.body.split("\n").map((line) => (
            <RuleLine line={line} />
          ))}
        </View>
      ))}
    </Scroll>
  );
}

/** A line of a rule: a short leading `Label:` reads bold, `code` spans
 * sit on a tint (`ruleSpans`). */
function RuleLine(props: { line: string }) {
  return (
    <Text class="select-text text-sm leading-5 text-foreground">
      {ruleSpans(props.line).map((span) =>
        span.style === "label" ? (
          <Text class="font-semibold">{span.text}</Text>
        ) : span.style === "code" ? (
          <Text class="bg-secondary">{span.text}</Text>
        ) : (
          <Text>{span.text}</Text>
        ),
      )}
    </Text>
  );
}

function HistoryBody(props: { bot: string; state: RulesState; shown: number | null; onPick: (version: number) => void }) {
  if (props.state.history.length === 0 || props.shown === null) return <Quiet text="No versions yet." />;
  return (
    <View class="max-h-[380px] min-h-[120px] flex-row gap-6">
      <Scroll class="w-[220px] border-r border-border" contentClass="gap-1 pr-3">
        {props.state.history.map((version) => (
          <BaseButton
            onPress={() => props.onPick(version.version)}
            accessibilityLabel={`Show version ${version.version}`}
            accessibilityState={{ selected: version.version === props.shown }}
            class={`cursor-pointer gap-0.5 rounded-(--radius) px-2.5 py-2 ${
              version.version === props.shown ? "bg-selected" : "hover:bg-hover"
            }`}
          >
            <View class="flex-row items-center gap-1.5">
              <Text
                class={`line-clamp-1 shrink text-[13px] font-medium text-foreground ${version.undone ? "line-through" : ""}`}
              >
                {version.title}
              </Text>
              <Text class="text-xs text-muted-foreground">{`v${version.version}`}</Text>
            </View>
            <View class="flex-row">
              <Text class="line-clamp-1 shrink text-xs text-muted-foreground">{version.author}</Text>
              <Text class="text-xs text-muted-foreground">{` · ${version.date}`}</Text>
            </View>
          </BaseButton>
        ))}
      </Scroll>
      <VersionDetail
        bot={props.bot}
        version={props.shown}
        kept={props.state.history.some((version) => version.version === props.shown)}
      />
    </View>
  );
}

/** The version shown; `kept` says the history still has it, since "View"
 * on an old rule change can name one the server no longer keeps. */
function VersionDetail(props: { bot: string; version: number; kept: boolean }) {
  const state = useBot(props.bot, (lease) => BotRules.version(lease, props.version), NO_VERSION).state;
  return (
    <Scroll class="flex-1" contentClass="gap-4">
      {() => {
        const now = state();
        if (!now.found) return <Quiet text={props.kept ? "Loading…" : `Version ${props.version} is no longer kept.`} />;
        return (
          <View class="gap-4">
            <If when={now.undone}>{(text) => <Text class="text-xs text-muted-foreground">{text()}</Text>}</If>
            <If when={now.words}>
              {(words) => <Text class="text-sm text-muted-foreground">{`From your message: ${words()}`}</Text>}
            </If>
            <Diff state={now} />
          </View>
        );
      }}
    </Scroll>
  );
}

/** The diff as a code block: a changed line on an 11% tint with a 2 pt bar
 * and its sign in its colour, the text in the body colour. */
function Diff(props: { state: VersionState }) {
  return (
    <View class="overflow-hidden rounded-(--radius) bg-secondary p-3">
      {props.state.diff.map((line) => {
        // Rust marks each line with a two-character sign ("+ ", "− ", "  ").
        const sign = line.tone === "add" ? "+" : line.tone === "remove" ? "-" : " ";
        const changed = line.tone !== "same";
        const tint = line.tone === "add" ? "border-success bg-success/10" : "border-destructive bg-destructive/10";
        return (
          <View class={`flex-row gap-2 border-l-2 pr-2 pl-1.5 ${changed ? tint : "border-transparent"}`}>
            <Text
              class={`font-mono text-[12.5px] leading-5 ${
                line.tone === "add" ? "text-success" : line.tone === "remove" ? "text-destructive" : "text-muted-foreground"
              }`}
            >
              {sign}
            </Text>
            <Text
              class={`flex-1 select-text font-mono text-[12.5px] leading-5 ${
                changed ? "text-foreground" : "text-muted-foreground"
              }`}
            >
              {line.text.slice(2)}
            </Text>
          </View>
        );
      })}
    </View>
  );
}

/** History's one action in the footer: step back from the newest version
 * (or clear the rules), or restore the older one shown; a failed restore
 * says why in red. */
function HistoryHint(props: { bot: string; version: number | null; name: string }) {
  if (props.version === null) return <Hint name={props.name} />;
  const state = useBot(props.bot, (lease) => BotRules.version(lease, props.version!), NO_VERSION).state;
  const restore = () => {
    const offered = untracked(state).restore;
    if (!offered || untracked(state).request.busy) return;
    BotRules.restore(props.bot, props.version!, offered.target, offered.expected).catch(() => {});
  };
  return (
    <View class="flex-row items-center gap-2">
      <If when={state().request.problem}>
        {(problem) => <Text class="shrink text-xs text-destructive">{`Could not restore: ${problem()}`}</Text>}
      </If>
      <If when={state().restore}>
        {(offered) => (
          <Button
            label={offered().target === 0 ? "Clear rules" : `Restore v${offered().target}`}
            icon={offered().target === 0 ? "trash" : "rotate-cw"}
            variant="ghost"
            size="sm"
            disabled={state().request.busy}
            onPress={restore}
          />
        )}
      </If>
    </View>
  );
}

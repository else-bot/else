// The lines of the transcript: the owner's messages on a raised card at the
// right, the bot's replies as Markdown across the reading width (streaming
// in), notes, the typing line, work between bots, email and the cards the
// bot waits on. Hovering a message shows its actions (react, reply, copy);
// the secondary button outside its text opens the same as a menu.
import { cleanup, Clipboard, computed, effect, type JSX, signal, Text, untracked, View } from "nsh";
import {
  Button as BaseButton,
  TextView,
  type TextViewCodeBlock,
  type TextViewRange,
  type TextViewRef,
} from "nsh/base";
import { isAvailable, type MenuItem } from "nsh/desktop";
import { showMenu } from "../ui/ContextMenu";
import {
  BotAvatar,
  type ChatLine,
  Chats,
  type ExchangeItem,
  Links,
  type MailItem,
  type OutcomeItem,
  type RoutineItem,
  type UnsentItem,
} from "else-native";
import { AskCard } from "../cards/AskCard";
import { DraftReceipt } from "../cards/DraftReceipt";
import { Receipt } from "../cards/Receipt";
import { keptDraft } from "../drafts";
import { focusComposer, select, setDetails } from "../store";
import type { SectionId } from "../settings/sections";
import { openSettings } from "../settings/sheet";
import { bots } from "else-native/session";
import { Button, IconButton } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { Files } from "./Files";
import { MailDialog } from "./MailDialog";
import { cutAtMarks, type Marks, marksIn, plainText } from "./findMarks";
import { flashed, lastFlash, revealMessage } from "./reveal";
import { switchModel } from "./switchModel";
import { viewRuleChange } from "./viewRuleChange";

/** A message that shows its actions while the pointer is over it (a
 * native hover style: nothing to keep per cell as cells are reused). */
function Hoverable(props: { bot: string; line: ChatLine; children: JSX.Element }) {
  // A message Find or a quote jumped to flashes for a moment.
  const lit = computed(() => flashed() === props.line.id);
  return (
    <View
      onContextMenu={(e) => openMessageMenu(props.bot, props.line, e.pagePosition)}
      class={`group relative rounded-(--radius-lg) ${lit() ? "bg-selected" : ""}`}
    >
      {props.children}
      <MessageActions bot={props.bot} line={props.line} />
    </View>
  );
}

/** A message's actions: Good and Bad Response on the bot's, Reply, Copy. */
function MessageActions(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  const react = (up: boolean) =>
    Chats.react(props.bot, line().id, up).catch(alertProblem("Couldn't confirm the reaction"));
  return (
    <View
      class="absolute -top-2 right-0 hidden flex-row gap-0.5 rounded-(--radius) border border-border bg-popover p-0.5 shadow-sm group-hover:flex"
    >
      <If when={line().kind === "bot"}>
        <IconButton icon="thumbs-up" size="sm" label="Good response" onPress={() => react(true)} />
        <IconButton icon="thumbs-down" size="sm" label="Bad response" onPress={() => react(false)} />
      </If>
      <IconButton icon="reply" size="sm" label="Reply" onPress={() => reply(props.bot, line())} />
      <IconButton icon="copy" size="sm" label="Copy" onPress={() => Clipboard.writeText(line().text)} />
    </View>
  );
}

export function Line(props: { bot: string; line: ChatLine }) {
  // A list cell shows other lines as it is reused. Its view is made again
  // only for a line of another kind or key, so a card keeps what is typed
  // into it; the views read `props.line` where they use it.
  const kind = computed(() => props.line.kind);
  // Which of a kind's views it takes: a sent message with actions or one
  // not confirmed yet, a note or a settled card's receipt. Read apart from
  // the line, which is a new object at each update of the chat, so an open
  // receipt stays open while a reply streams.
  const form = computed(() => {
    const line = props.line;
    if (line.unsent) return "unsent";
    if (line.receipt) return "receipt";
    return line.draftReceipt ? "draft-receipt" : "";
  });
  const shape = computed(() => `${kind()}:${form()}:${props.line.key}`);
  return (
    <View>
      {/* The first line of each day names it, as the GPUI app does. */}
      <If when={props.line.day}>
        {(day) => (
          <View class="items-center pt-4 pb-2">
            <Text role="header" class="text-xs text-faint-foreground">
              {day()}
            </Text>
          </View>
        )}
      </If>
      <If when={props.line.routine}>{(run) => <RoutineBanner bot={props.bot} run={run()} />}</If>
      <If when={props.line.fromTask}>
        {(from) => <Text class="px-1 pt-1 text-xs text-muted-foreground">{from()}</Text>}
      </If>
      {() => {
        shape();
        switch (kind()) {
          case "owner":
            // A message not confirmed yet has no actions of its own.
            if (form() === "unsent") return <OwnerMessage bot={props.bot} line={props.line} />;
            return (
              <Hoverable bot={props.bot} line={props.line}>
                <OwnerMessage bot={props.bot} line={props.line} />
              </Hoverable>
            );
          case "bot":
            return (
              <Hoverable bot={props.bot} line={props.line}>
                <BotMessage bot={props.bot} line={props.line} />
              </Hoverable>
            );
          case "note":
            return form() === "receipt" ? (
              <Receipt receipt={props.line.receipt!} />
            ) : form() === "draft-receipt" ? (
              <DraftReceipt bot={props.bot} receipt={props.line.draftReceipt!} />
            ) : (
              <View class="flex-row flex-wrap items-center justify-center gap-x-2 py-2">
                <Text class="text-center text-xs leading-4 text-muted-foreground">{props.line.text}</Text>
                {/* An installed skill's receipt opens it in Settings, as in the GPUI app. */}
                <If when={props.line.settings}>
                  {(section) => (
                    <Button
                      label="Open in Settings"
                      size="sm"
                      variant="ghost"
                      onPress={() => openSettings(section() as SectionId)}
                    />
                  )}
                </If>
              </View>
            );
          case "exchange":
            return <Exchange exchange={props.line.exchange!} />;
          case "rule":
            return <RuleChange bot={props.bot} line={props.line} />;
          case "event":
            return <EventLine line={props.line} />;
          case "mail":
            return <Mail mails={props.line.mails} />;
          case "ask":
            return <AskCard bot={props.bot} ask={props.line.ask!} />;
          case "gap":
            return <Gap bot={props.bot} line={props.line} />;
          case "quiet":
            return <QuietRuns bot={props.bot} line={props.line} />;
          case "divider":
            return <Divider text={props.line.text} />;
          case "end":
            // Where the latest reply ends; the transcript watches it.
            return <View class="h-px" />;
          default:
            return <Typing />;
        }
      }}
    </View>
  );
}

/** Goes to the message the reply `item` quotes and flashes it, loading
 * the messages around it first when they are not loaded. */
function goToQuoted(bot: string, item: string, passage: number | null = null) {
  Chats.findQuoted(bot, item, passage)
    .then((spot) => Chats.reveal(bot, spot.item, spot.seq).then(() => revealMessage(bot, spot.item)))
    .catch(alertProblem("Couldn't go to the original message"));
}

/** Quotes `line` in the next message, and goes to the composer. */
function reply(bot: string, line: ChatLine) {
  Chats.replyTo(bot, line.id).then(focusComposer, alertProblem("Couldn't reply to this message"));
}

/** The message's menu at the pointer: react to a bot's message, reply to
 * either, copy its text. */
function openMessageMenu(bot: string, line: ChatLine, at?: { x: number; y: number }) {
  if (!isAvailable) return;
  const items: (MenuItem | false)[] = [
    line.kind === "bot" && {
      label: "Good Response",
      onSelect: () => Chats.react(bot, line.id, true).catch(alertProblem("Couldn't confirm the reaction")),
    },
    line.kind === "bot" && {
      label: "Bad Response",
      onSelect: () => Chats.react(bot, line.id, false).catch(alertProblem("Couldn't confirm the reaction")),
    },
    line.kind === "bot" && { type: "separator" },
    { label: "Reply", onSelect: () => reply(bot, line) },
    { label: "Copy", onSelect: () => Clipboard.writeText(line.text) },
  ];
  showMenu(items, at);
}

function OwnerMessage(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  const words = () => line().pieces.map((piece) => piece.text).join("");
  const found = marksIn(props.bot, () => line().id, words);
  // Find's matches, else the passages the next message cites.
  const cited = citedIn(() => line().cited, words);
  const marks = computed(() => (found().ranges.length > 0 ? found() : { ranges: cited(), current: null }));
  const markClass = () => (found().ranges.length > 0 ? MARK_CLASS : CITED_MARK_CLASS);
  return (
    <View class="items-end gap-1 py-1.5">
      <If when={line().files.length > 0}>
        <Files bot={props.bot} files={line().files} trailing />
      </If>
      <If when={line().text !== ""}>
        <View
          class="max-w-[75%] gap-1.5 rounded-(--radius-lg) bg-bubble-owner px-4 py-3"
        >
          {/* A reply shows the message it quotes above the owner's words. */}
          <If when={line().quoted}>
            {(quoted) => (
              <BaseButton
                onPress={() => goToQuoted(props.bot, line().id)}
                accessibilityLabel={`Go to the original message: ${quoted()}`}
                class="cursor-pointer border-l-2 border-border pl-2 hover:opacity-80"
              >
                <Text class="line-clamp-3 text-[13px] leading-[18px] text-muted-foreground">{quoted()}</Text>
              </BaseButton>
            )}
          </If>
          {/* A reply to several passages: each numbered, a press goes to
              where it was cited from, then what the owner said of it. */}
          {line().passages.map((passage) => (
            <View class="gap-1">
              <BaseButton
                onPress={() => goToQuoted(props.bot, line().id, passage.number)}
                accessibilityLabel={`Go to passage ${passage.number}: ${passage.excerpt}`}
                class="cursor-pointer flex-row gap-1.5 border-l-2 border-border pl-2 hover:opacity-80"
              >
                <Text class="text-[13px] leading-[18px] font-semibold text-muted-foreground">{`${passage.number} ·`}</Text>
                <Text class="flex-1 text-[13px] leading-[18px] text-muted-foreground">{passage.excerpt}</Text>
              </BaseButton>
              <If when={passage.comment !== ""}>
                <Text class="select-text text-sm leading-[22px] text-foreground">{passage.comment}</Text>
              </If>
            </View>
          ))}
          {/* Mentions of bots show in bold, the rest exactly as typed; Find
              marks its matches. */}
          <If when={line().pieces.length > 0}>
            <Text class="select-text text-sm leading-[22px] text-foreground">
              {cutAtMarks(line().pieces, marks()).map((piece) => (
                <Text class={`${piece.mention ? "font-semibold" : ""} ${markClass()[piece.mark]}`}>{piece.text}</Text>
              ))}
            </Text>
          </If>
        </View>
      </If>
      <If when={line().time}>{(time) => <Text class="text-xs text-faint-foreground">{time()}</Text>}</If>
      <If when={line().outcome}>{(outcome) => <Outcome bot={props.bot} outcome={outcome()} />}</If>
      <If when={line().unsent}>{(unsent) => <Unsent bot={props.bot} unsent={unsent()} />}</If>
    </View>
  );
}

const UNSENT_TONE: Record<string, { text: string; dot: string | null }> = {
  pending: { text: "text-muted-foreground", dot: null },
  warning: { text: "text-warning", dot: "bg-warning" },
  danger: { text: "text-destructive", dot: "bg-destructive" },
};

/** Where a message the server has not confirmed stands, as the GPUI app
 * words it, and what the owner can do: Retry under its request ID, Switch
 * model, Edit (back to the composer) and Dismiss. */
function Unsent(props: { bot: string; unsent: UnsentItem }) {
  const unsent = () => props.unsent;
  const tone = () => UNSENT_TONE[unsent().tone] ?? UNSENT_TONE.pending;
  const failed = (title: string) => alertProblem(title);
  const edit = () =>
    Chats.editUnsent(props.bot, unsent().request).then((words) => {
      if (words === null) return;
      const draft = keptDraft(props.bot);
      const now = draft();
      draft.set(now.trim() === "" ? words : `${now}\n${words}`);
      focusComposer();
    }, failed("Couldn't edit the message"));
  return (
    <View class="flex-row flex-wrap items-center justify-end gap-x-2">
      <If when={tone().dot}>{(dot) => <View class={`size-1.5 rounded-full ${dot()}`} />}</If>
      <Text
        tooltip={unsent().reason ?? undefined}
        accessibilityLabel={unsent().reason ? `${unsent().status}: ${unsent().reason}` : unsent().status}
        class={`text-xs ${tone().text}`}
      >
        {unsent().status}
      </Text>
      <If when={unsent().retry || unsent().edit || unsent().dismiss}>
        <Text class="text-xs text-muted-foreground">·</Text>
      </If>
      <If when={unsent().retry}>
        <Button
          label="Retry"
          size="sm"
          variant="ghost"
          accessibilityLabel="Send this message again"
          onPress={() => Chats.retryUnsent(props.bot, unsent().request).catch(failed("Couldn't send the message"))}
        />
      </If>
      <If when={unsent().switchModel}>
        <Button label="Switch model" size="sm" variant="ghost" onPress={() => switchModel(props.bot)} />
      </If>
      <If when={unsent().edit}>
        <Button label="Edit" size="sm" variant="ghost" accessibilityLabel="Edit this message" onPress={edit} />
      </If>
      <If when={unsent().dismiss}>
        <Button
          label="Dismiss"
          size="sm"
          variant="ghost"
          accessibilityLabel="Dismiss this message"
          onPress={() => Chats.dismissUnsent(props.bot, unsent().request).catch(failed("Couldn't dismiss the message"))}
        />
      </If>
    </View>
  );
}

/** What became of the reply to an owner's message, and Retry. */
function Outcome(props: { bot: string; outcome: OutcomeItem }) {
  const outcome = () => props.outcome;
  const retry = () => {
    const { retryTurn, retryAttempt } = outcome();
    if (retryTurn && retryAttempt != null) Chats.retry(props.bot, retryTurn, retryAttempt);
  };
  return (
    <View class="items-end gap-1">
      <Text class={`text-xs ${outcome().failed ? "text-destructive" : "text-muted-foreground"}`}>{outcome().label}</Text>
      <If when={outcome().switchModel}>
        <Button label="Switch model" size="sm" variant="ghost" onPress={() => switchModel(props.bot)} />
      </If>
      <If when={outcome().retryTurn}>
        <Button
          label={outcome().retrying ? "Retrying…" : "Retry"}
          size="sm"
          variant="ghost"
          disabled={outcome().retrying}
          accessibilityLabel="Retry this message"
          onPress={retry}
        />
      </If>
      <If when={outcome().retryError}>{(error) => <Text class="text-xs text-destructive">{error()}</Text>}</If>
    </View>
  );
}

/** How Markdown parts look in replies: code and tables on a quiet fill. */
export const replyClasses = {
  root: "gap-3",
  codeBlock: "rounded-(--radius) bg-muted",
  // Copy shows at all times, as the GPUI app's does, over a top row the
  // code leaves free for it.
  codeBlockHeader: "opacity-100",
  codeBlockCode: "px-3 pt-8 pb-3 text-[13px] leading-5",
  // Tables as the GPUI app draws them: no frame or fill, a rule under
  // each row, the header in a quieter tone.
  table: "bg-transparent",
  tableGrid: "border-0 bg-transparent",
  tableHead: "bg-transparent",
  tableRow: "bg-transparent",
  tableCell: "border-0 border-b border-border bg-transparent py-2 pl-0 pr-4",
  tableHeaderCell: "font-medium text-muted-foreground",
  blockquote: "border-l-[3px] border-border pl-3 text-muted-foreground",
  link: "text-primary",
  // Find's matches, as the GPUI app paints them.
  searchMatch: "bg-warning/30",
  currentSearchMatch: "bg-warning/65",
};

/** How long the transcript's animated scroll to a message takes, before a
 * reply scrolls on to its current match. */
const REVEAL_AFTER_MS = 400;

/** An owner message's text: plain, a match, the current match. */
const MARK_CLASS = ["", replyClasses.searchMatch, replyClasses.currentSearchMatch] as const;

/** A passage the next message cites, as the GPUI app tints it. */
const CITED = "bg-primary/22";
const CITED_MARK_CLASS = ["", CITED, CITED] as const;
const citedClasses = { ...replyClasses, searchMatch: CITED, currentSearchMatch: CITED };

const NO_CITED: TextViewRange[] = [];

/** Where the passages `cited` from a message show in `text`, its plain
 * text (read only while something of it is cited). */
function citedIn(cited: () => string[], text: () => string): () => TextViewRange[] {
  const ranges = computed(() => {
    const passages = cited();
    return passages.length === 0 ? NO_CITED : Chats.citedRanges(text(), passages);
  });
  return ranges;
}

/** What every reply's Markdown does: its code blocks carry Copy, and a
 * link opens where it goes (a web page in the browser, a local file in
 * its default app). */
export const copyCode = [{ id: "copy", label: "Copy code" }];
export function openLink({ url }: { url: string }) {
  Links.open(url).catch(alertProblem("Couldn't open the link"));
}

/** A reply's Markdown, selectable. Its code blocks name their language
 * beside Copy, as the GPUI app's do. While the reply streams in, they keep
 * the text view's own code blocks (with Copy alone), which highlight only
 * the lines that changed. */
export function ReplyText(props: {
  markdown: string;
  streaming?: boolean;
  class: string;
  /** Find's matches in it. */
  marks?: Marks;
  /** The passages of it the next message cites, marked while Find marks none. */
  cited?: TextViewRange[];
  ref?: (view: TextViewRef) => void;
}) {
  const citing = () => (props.marks?.ranges.length ?? 0) === 0 && (props.cited?.length ?? 0) > 0;
  return (
    <TextView
      ref={props.ref}
      markdown={props.markdown}
      searchMatches={citing() ? props.cited : (props.marks?.ranges ?? [])}
      currentSearchMatch={citing() ? null : (props.marks?.current ?? null)}
      options={{ streaming: props.streaming ?? false }}
      selectable
      classes={citing() ? citedClasses : replyClasses}
      codeBlockActions={copyCode}
      renderCodeBlock={props.streaming ? undefined : (block) => <CodeBlock block={block} />}
      onLinkPress={openLink}
      class={props.class}
    />
  );
}

/** A finished code block: the text view's own, highlighted by its language,
 * with the language and Copy over its top right corner. */
function CodeBlock(props: { block: TextViewCodeBlock }) {
  const block = () => props.block;
  // A fence longer than any run of backticks in the code.
  const fence = () => "`".repeat(Math.max(3, ...(block().code.match(/`+/g) ?? []).map((run) => run.length + 1)));
  const copied = signal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));
  const copy = () => {
    Clipboard.writeText(block().code);
    copied.set(true);
    clearTimeout(timer);
    timer = setTimeout(() => copied.set(false), 1500);
  };
  return (
    <View>
      <TextView
        markdown={`${fence()}${block().language ?? ""}\n${block().code}\n${fence()}`}
        selectable
        classes={replyClasses}
        class="w-full"
      />
      <View class="absolute top-1.5 right-1.5 flex-row items-center gap-1.5">
        <If when={block().language}>
          {(language) => <Text class="text-xs text-muted-foreground">{language()}</Text>}
        </If>
        <IconButton
          icon={copied() ? "check" : "copy"}
          size="sm"
          label={copied() ? "Copied" : "Copy code"}
          onPress={copy}
        />
      </View>
    </View>
  );
}

function BotMessage(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  const marks = marksIn(
    props.bot,
    () => line().id,
    () => plainText(line().markdown),
  );
  const cited = citedIn(
    () => line().cited,
    () => plainText(line().markdown),
  );
  // Each time Find brings the message in (it flashes), a long one then
  // scrolls on to the paragraph holding the current match, once the
  // transcript's own scroll to it has run.
  let view: TextViewRef | undefined;
  effect(() => {
    const now = lastFlash();
    if (!now || now.item !== untracked(line).id) return;
    const timer = setTimeout(() => {
      const { ranges, current } = untracked(marks);
      if (current !== null) view?.revealRange(ranges[current]);
    }, REVEAL_AFTER_MS);
    return () => clearTimeout(timer);
  });
  // The first of a run of its turn's replies reads under the bot's face
  // and name, as in the GPUI app.
  const speaker = () => (line().speaks ? bots().find((bot) => bot.id === props.bot) : undefined);
  return (
    <View class="w-full gap-1.5 py-2">
      <If when={speaker()}>
        {(bot) => (
          <View class="flex-row items-center gap-1.5">
            <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={18} />
            <Text class="text-[13px] font-semibold text-foreground">{bot().name}</Text>
          </View>
        )}
      </If>
      <If when={line().files.length > 0}>
        <Files bot={props.bot} files={line().files} />
      </If>
      <ReplyText
        markdown={line().markdown}
        streaming={line().streaming}
        marks={marks()}
        cited={cited()}
        ref={(ref) => (view = ref)}
        class="w-full text-sm leading-[22px] text-foreground"
      />
      <If when={line().reaction}>
        {(mark) => (
          <Text accessibilityLabel={line().reactionLabel ?? undefined} class="text-sm">
            {mark()}
          </Text>
        )}
      </If>
      <If when={line().time}>{(time) => <Text class="text-xs text-faint-foreground">{time()}</Text>}</If>
    </View>
  );
}

/** Messages not loaded between two loaded ones; a press loads them. */
function Gap(props: { bot: string; line: ChatLine }) {
  return (
    <View class="items-center py-1">
      <Button
        label={props.line.text}
        size="sm"
        variant="ghost"
        onPress={() => Chats.loadGap(props.bot, props.line.id).catch(alertProblem("Couldn't load earlier messages"))}
      />
    </View>
  );
}

/** The line over a routine run's messages, as the GPUI app names the run:
 * a press opens the routines in bot details; the latest failed run offers
 * Retry, which runs the routine now and shows how it goes there. */
function RoutineBanner(props: { bot: string; run: RoutineItem }) {
  const run = () => props.run;
  const retry = (routine: string) => {
    setDetails(true);
    Chats.retryRoutine(props.bot, routine).catch(alertProblem("Couldn't retry the routine"));
  };
  return (
    <View class="flex-row items-center gap-1 pt-1">
      <BaseButton
        onPress={() => setDetails(true)}
        accessibilityLabel={`${run().label} ${run().name}, ${run().meta}. View routines in bot details`}
        class="flex-1 cursor-pointer flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-hover"
      >
        <Icon name="clock" tone="muted" size="xs" />
        <Text class="text-xs text-muted-foreground">{run().label}</Text>
        <Text class="line-clamp-1 shrink text-xs font-medium text-foreground">{run().name}</Text>
        <View class="flex-1" />
        <Text class="text-xs text-muted-foreground">{run().meta}</Text>
      </BaseButton>
      <If when={run().retry}>
        {(routine) => (
          <Button
            label="Retry"
            accessibilityLabel={run().retryLabel}
            size="sm"
            variant="ghost"
            onPress={() => retry(routine())}
          />
        )}
      </If>
    </View>
  );
}

/** Routine runs with no news, folded to one line; a press shows their messages. */
function QuietRuns(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  return (
    <BaseButton
      onPress={() => Chats.toggleQuiet(props.bot, line().key).catch(alertProblem("Couldn't show these runs"))}
      accessibilityLabel={`${line().text} ${line().detail}, ${line().meta}. ${line().open ? "Hide" : "Show"} the run's replies`}
      class="cursor-pointer flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-hover"
    >
      <Icon name="hourglass" tone="muted" size="xs" />
      <Text class="text-xs text-muted-foreground">{line().text}</Text>
      <Text class="line-clamp-1 shrink text-xs font-medium text-foreground">{line().detail}</Text>
      <View class="flex-1" />
      <Text class="text-xs text-muted-foreground">{line().meta}</Text>
      <Icon name={line().open ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
    </BaseButton>
  );
}

/** "New messages", above the replies unread when the chat opened. */
function Divider(props: { text: string }) {
  return (
    <View class="flex-row items-center gap-3 py-2">
      <View class="h-px flex-1 bg-primary opacity-60" />
      <Text class="text-[11px] font-semibold text-primary">{props.text}</Text>
      <View class="h-px flex-1 bg-primary opacity-60" />
    </View>
  );
}

function Typing() {
  return (
    <View accessibilityLabel="Typing" class="flex-row items-center gap-1 py-3">
      <View class="size-1.5 rounded-full bg-primary opacity-80" />
      <View class="size-1.5 rounded-full bg-primary opacity-60" />
      <View class="size-1.5 rounded-full bg-primary opacity-40" />
    </View>
  );
}

/** Work handed between bots, as the GPUI app shows it: one line (who
 * replies to whom, the task's title, the reply's start, where it stands)
 * that opens to the block, and back. The task waits behind "Show task";
 * another bot's long reply folds behind "Show more". This bot's own reply
 * to a task it received follows as its own message. */
function Exchange(props: { exchange: ExchangeItem }) {
  const exchange = () => props.exchange;
  const open = signal(props.exchange.open);
  const taskOpen = signal(false);
  const unfolded = signal(false);
  const received = () => exchange().status === null;
  const speaker = () => bots().find((bot) => bot.id === exchange().speaker);
  const statusTone = () =>
    exchange().tone === "needs" ? "text-primary" : exchange().tone === "failed" ? "text-destructive" : "text-faint-foreground";
  const header = (
    <BaseButton
      onPress={() => {
        open.update((now) => !now);
        if (!open()) {
          taskOpen.set(false);
          unfolded.set(false);
        }
      }}
      accessibilityLabel={`${exchange().label}. ${open() ? "Hide reply" : `Show reply. ${exchange().preview}`}`}
      class="min-h-7 cursor-pointer flex-row items-center gap-2 rounded-(--radius) px-1 hover:bg-hover"
    >
      <If when={speaker()}>
        {(bot) => <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={18} />}
      </If>
      <Text class="shrink-0 text-[13px] text-muted-foreground">{exchange().voice}</Text>
      <If when={exchange().title}>
        {(title) => <Text class="line-clamp-1 max-w-[40%] shrink text-[13px] font-medium text-foreground">{title()}</Text>}
      </If>
      <Text class="line-clamp-1 flex-1 text-[13px] text-muted-foreground">{open() ? "" : exchange().preview}</Text>
      <View class="flex-row items-center gap-1">
        <If when={exchange().tone === "needs"}>
          <View class="size-1.5 rounded-full bg-primary" />
        </If>
        <Text class={`text-xs ${statusTone()}`}>{exchange().statusLabel}</Text>
      </View>
      <Icon name={open() ? "chevron-down" : "chevron-right"} tone="faint" size="xs" />
    </BaseButton>
  );
  return (
    <View class="my-1 gap-1">
      {header}
      <If when={open()}>
        <View class="gap-2 pb-2 pl-[30px]">
          <View class="flex-row gap-1">
            <Button
              label={taskOpen() ? "Hide task" : "Show task"}
              accessibilityLabel={`${taskOpen() ? "Hide" : "Show"} the task ${
                received() ? `from ${exchange().peerName}` : `sent to ${exchange().peerName}`
              }`}
              size="sm"
              variant="ghost"
              onPress={() => taskOpen.update((now) => !now)}
            />
            <Button
              label="Open chat"
              accessibilityLabel={`Open chat with ${exchange().peerName}`}
              size="sm"
              variant="ghost"
              onPress={() => select(exchange().peer)}
            />
          </View>
          <If when={taskOpen()}>
            <View class="gap-1 border-l border-border pl-3">
              <Text class="text-xs text-muted-foreground">{exchange().taskHeading}</Text>
              <Text class="select-text text-sm leading-5 text-muted-foreground">{exchange().prompt}</Text>
            </View>
          </If>
          <If when={exchange().reason}>
            {(reason) => (
              <Text class={`text-sm ${exchange().tone === "failed" ? "text-destructive" : "text-muted-foreground"}`}>
                {reason()}
              </Text>
            )}
          </If>
          <If when={exchange().forYou}>
            {(line) => <Text class="text-sm font-medium text-foreground">{line()}</Text>}
          </If>
          <If when={!received()}>
            <View class="border-l-2 border-border pl-3">
              <If when={exchange().answer.trim() === ""}>
                <Text class="text-sm text-muted-foreground">{exchange().preview}</Text>
              </If>
              <If when={exchange().answer.trim() !== ""}>
                <ReplyText
                  markdown={!unfolded() && exchange().answerFolded ? exchange().answerFolded! : exchange().answer}
                  class="text-[13px] leading-5 text-foreground"
                />
              </If>
            </View>
            <If when={exchange().answerFolded}>
              <Button
                label={unfolded() ? "Show less" : "Show more"}
                accessibilityLabel={
                  unfolded()
                    ? `Show less of the reply from ${exchange().peerName}`
                    : `Show the full reply from ${exchange().peerName}`
                }
                size="sm"
                variant="ghost"
                onPress={() => unfolded.update((now) => !now)}
              />
            </If>
          </If>
        </View>
      </If>
    </View>
  );
}

/** The bot changed a rule: one line, struck through once undone, with
 * View, which opens that version of the rules (and its Undo). */
function RuleChange(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  const [verb, ...section] = line().text.split(" · ");
  return (
    <View class="min-h-7 flex-row items-center gap-2 px-1">
      <Icon name="file-text" tone="faint" size="xs" />
      <Text class={`shrink-0 text-[13px] text-muted-foreground ${line().undone ? "line-through" : ""}`}>{verb}</Text>
      <Text
        class={`line-clamp-1 flex-1 text-[13px] font-medium ${
          line().undone ? "text-muted-foreground line-through" : "text-foreground"
        }`}
      >
        {section.join(" · ")}
      </Text>
      <If when={line().meta}>
        <Text class="text-[12.5px] text-faint-foreground">{line().meta}</Text>
      </If>
      <Button
        label="View"
        accessibilityLabel={`View the change to ${line().detail}`}
        size="sm"
        variant="ghost"
        onPress={() => viewRuleChange(props.bot, line().version ?? 0)}
      />
    </View>
  );
}

/** A change the bot made, on one line: "Updated routine · Inbox check"
 * with View (the routines in bot details), or "Created bot · Scout" with
 * Details (who made it and why) and Open chat. */
function EventLine(props: { line: ChatLine }) {
  const event = () => props.line.event!;
  const open = signal(false);
  // The new bot's face while it exists, as the GPUI app leads the line.
  const face = () => bots().find((bot) => bot.id === event().bot);
  return (
    <View class="gap-1">
      <View class="min-h-7 flex-row items-center gap-2 px-1">
        <If
          when={face()}
          else={<Icon name={event().action === "routines" ? "clock" : "users"} tone="faint" size="xs" />}
        >
          {(bot) => <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={18} />}
        </If>
        <Text class="shrink-0 text-[13px] text-muted-foreground">{event().verb}</Text>
        <Text class="line-clamp-1 flex-1 text-[13px] font-medium text-foreground">{event().name}</Text>
        <If when={event().action === "routines"}>
          <Button
            label="View"
            accessibilityLabel="View routines in bot details"
            size="sm"
            variant="ghost"
            onPress={() => setDetails(true)}
          />
        </If>
        <If when={event().action === "bot"}>
          <Button
            label="Details"
            accessibilityLabel={open() ? "Hide created bot details" : "Show created bot details"}
            size="sm"
            variant="ghost"
            onPress={() => open.update((now) => !now)}
          />
          <If when={event().bot}>
            {(bot) => (
              <Button
                label="Open chat"
                accessibilityLabel={`Open chat with ${event().name}`}
                size="sm"
                variant="ghost"
                onPress={() => select(bot())}
              />
            )}
          </If>
        </If>
      </View>
      <If when={open()}>
        <View class="gap-2 px-4 pb-2">
          <If when={event().creator}>{(by) => <Text class="text-xs text-muted-foreground">{by()}</Text>}</If>
          <If when={event().purpose}>
            {(purpose) => <Text class="select-text text-sm text-foreground">{purpose()}</Text>}
          </If>
        </View>
      </If>
    </View>
  );
}

/** Email that woke the bot; a press reads it. */
function Mail(props: { mails: MailItem[] }) {
  const reading = signal<number | null>(null);
  return (
    <View class="my-2 gap-3 rounded-(--radius-lg) border border-border bg-card p-4">
      <View class="flex-row items-center gap-1.5">
        <Icon name="mail" tone="primary" size="xs" />
        <Text class="text-[11px] font-semibold tracking-wide text-primary">NEW EMAIL</Text>
      </View>
      {props.mails.map((mail, index) => (
        <BaseButton
          onPress={() => !mail.gone && reading.set(index)}
          disabled={mail.gone}
          accessibilityLabel={`Email ${mail.from.replace(/^From /, "from ")}: ${mail.subject}`}
          class={`gap-0.5 rounded-(--radius) p-1 ${mail.gone ? "" : "cursor-pointer hover:bg-hover"}`}
        >
          <Text class="line-clamp-1 text-xs text-muted-foreground">{mail.from}</Text>
          <Text class="line-clamp-2 text-[13px] font-semibold text-foreground">{mail.subject}</Text>
          <If when={mail.place}>{(place) => <Text class="text-xs text-muted-foreground">{place()}</Text>}</If>
        </BaseButton>
      ))}
      <If when={reading() !== null}>
        <MailDialog mails={props.mails} start={reading() ?? 0} onClose={() => reading.set(null)} />
      </If>
    </View>
  );
}

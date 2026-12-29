// The lines of a chat's transcript: the owner's bubbles, the bot's Markdown
// replies, notes, the typing line, work between bots, email and the cards
// the bot waits on.
import { Clipboard, computed, Image, signal, Text, token, View } from "nsh";
import { Button, ContextMenu, TextView } from "nsh/base";
import { Haptics } from "nsh/mobile";
import { type ChatLine, Chats, type ExchangeItem, type MailItem, type OutcomeItem } from "else-native";
import chevronRight from "../../assets/chevron-right.svg";
import { showError } from "../alerts";
import { nav } from "../nav";
import { AskCard } from "./asks/AskCard";
import { Files } from "./Files";
import { ToReply } from "./Swipe";

export function Line(props: { bot: string; line: ChatLine }) {
  // A list cell shows other lines as it is reused. Its view is built again
  // only for a line of another kind or key, so a card keeps what is typed
  // into it; the views read `props.line` where they use it, so an update of
  // the same line reaches them in place.
  const kind = computed(() => props.line.kind);
  const shape = computed(() => `${kind()}:${props.line.key}`);
  return (
    <View>
      {() => {
        shape();
        switch (kind()) {
          case "owner":
            return (
              <WithMenu bot={props.bot} line={props.line}>
                <OwnerBubble bot={props.bot} line={props.line} />
              </WithMenu>
            );
          case "bot":
            return (
              <WithMenu bot={props.bot} line={props.line}>
                <BotBubble bot={props.bot} line={props.line} />
              </WithMenu>
            );
          case "rule":
          case "event":
          case "note":
            return (
              <View class="items-center px-6 py-2">
                <Text class="text-center text-xs leading-4 text-muted-foreground">{props.line.text}</Text>
              </View>
            );
          case "exchange":
            return <Exchange exchange={props.line.exchange!} />;
          case "mail":
            return <Mail bot={props.bot} mails={props.line.mails} />;
          case "ask":
            return <AskCard bot={props.bot} ask={props.line.ask!} />;
          case "quiet":
            return <QuietRuns bot={props.bot} line={props.line} />;
          case "gap":
            // Only a desktop's Find loads windows with gaps between them.
            return <View />;
          default:
            return <Typing />;
        }
      }}
    </View>
  );
}

function OwnerBubble(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  return (
    <View class="items-end gap-1 px-4 py-[3px]">
      <If when={line().files.length > 0}>
        <Files bot={props.bot} files={line().files} trailing />
      </If>
      <If when={line().text !== ""}>
        <View class="max-w-[78%] gap-1.5 rounded-[18px] bg-bubble-owner px-3.5 py-2">
          {/* A reply shows the message it quotes above the owner's words. */}
          <If when={line().quoted}>
            {(quoted) => (
              <View class="border-l-2 border-white/60 pl-2">
                <Text class="line-clamp-3 text-sm leading-[19px] text-white/80">{quoted()}</Text>
              </View>
            )}
          </If>
          {/* A reply to several passages: each numbered, then what the
              owner said of it. */}
          {line().passages.map((passage) => (
            <View class="gap-1">
              <View class="border-l-2 border-white/60 pl-2">
                <Text class="text-sm leading-[19px] text-white/80">{`${passage.number} · ${passage.excerpt}`}</Text>
              </View>
              <If when={passage.comment !== ""}>
                <Text class="select-text text-[17px] leading-[22px] text-white">{passage.comment}</Text>
              </If>
            </View>
          ))}
          {/* Mentions of bots show in bold, the rest exactly as typed. */}
          <If when={line().pieces.length > 0}>
            <Text class="select-text text-[17px] leading-[22px] text-white">
              {line().pieces.map((piece) => (
                <Text class={piece.mention ? "font-bold" : ""}>{piece.text}</Text>
              ))}
            </Text>
          </If>
        </View>
      </If>
      <If when={line().outcome}>{(outcome) => <OutcomeLine bot={props.bot} outcome={outcome()} />}</If>
    </View>
  );
}

/** What became of the reply to an owner's message, and Retry. */
function OutcomeLine(props: { bot: string; outcome: OutcomeItem }) {
  const outcome = () => props.outcome;
  const retry = () => {
    const { retryTurn, retryAttempt } = outcome();
    if (retryTurn && retryAttempt != null) Chats.retry(props.bot, retryTurn, retryAttempt);
  };
  return (
    <View class="items-end gap-1">
      <Text class={`pt-1 text-xs ${outcome().failed ? "text-destructive" : "text-muted-foreground"}`}>
        {outcome().label}
      </Text>
      <If when={outcome().retryTurn}>
        <Button
          onPress={retry}
          disabled={outcome().retrying}
          accessibilityLabel="Retry this message"
          class="px-2 py-1 active:opacity-50 disabled:opacity-45"
        >
          <Text class="text-[15px] font-semibold text-primary">{outcome().retrying ? "Retrying…" : "Retry"}</Text>
        </Button>
      </If>
      <If when={outcome().retryError}>{(error) => <Text class="text-xs text-destructive">{error()}</Text>}</If>
    </View>
  );
}

/** How Markdown parts look in replies: code and tables on a quiet fill. */
const replyClasses = {
  root: "gap-3",
  codeBlock: "rounded-xl bg-muted",
  codeBlockHeader: "px-3 pt-2",
  codeBlockCode: "p-3 text-sm leading-5",
  table: "rounded-[10px] border border-border",
  tableHead: "bg-muted",
  tableCell: "border-t-[0.5px] border-border px-3 py-2",
  blockquote: "border-l-[3px] border-border pl-3 text-muted-foreground",
  link: "text-primary",
};

function BotBubble(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  return (
    <View class="w-full gap-1 px-4 pt-1.5 pb-2.5">
      <If when={line().files.length > 0}>
        <Files bot={props.bot} files={line().files} />
      </If>
      <TextView
        markdown={line().markdown}
        options={{ streaming: line().streaming }}
        selectable
        classes={replyClasses}
        class="w-full text-[17px] leading-6 text-foreground"
      />
      <If when={line().reaction}>
        {(mark) => (
          <Text accessibilityLabel={line().reactionLabel ?? undefined} class="text-[15px]">
            {mark()}
          </Text>
        )}
      </If>
    </View>
  );
}

/** Routine runs with no news, folded to one line; a tap shows their messages. */
function QuietRuns(props: { bot: string; line: ChatLine }) {
  const line = () => props.line;
  return (
    <Button
      onPress={() => Chats.toggleQuiet(props.bot, line().key).catch(() => {})}
      accessibilityLabel={`${line().text} ${line().detail}, ${line().meta}. ${line().open ? "Hide" : "Show"} the run's replies`}
      class="items-center px-6 py-2"
    >
      <Text class="text-center text-xs leading-4 text-muted-foreground">
        {`${line().detail} · ${line().meta}`}
      </Text>
    </Button>
  );
}

function Typing() {
  return (
    <View class="items-start px-4 py-[3px]">
      <View accessibilityLabel="Typing" class="rounded-[18px] bg-bubble-bot px-3.5 py-2.5">
        <Text class="text-[17px] tracking-[2px] text-muted-foreground">•••</Text>
      </View>
    </View>
  );
}

/** A message with the system's long-press menu: react to the bot's message,
 * reply to either, or copy its text; a drag to the right replies too. */
function WithMenu(props: { bot: string; line: ChatLine; children: ReturnType<typeof View> }) {
  const owner = () => props.line.kind === "owner";
  const items = () => [
    ...(owner()
      ? []
      : [
          { id: "up", label: "Good Response", icon: "hand.thumbsup" },
          { id: "down", label: "Bad Response", icon: "hand.thumbsdown" },
        ]),
    { id: "reply", label: "Reply", icon: "arrowshape.turn.up.left" },
    { id: "copy", label: "Copy", icon: "doc.on.doc" },
  ];
  const act = ({ id }: { id: string }) => {
    const { id: item, text } = props.line;
    if (id === "up" || id === "down") {
      Haptics.impact("light");
      Chats.react(props.bot, item, id === "up").catch(showError("Couldn't confirm the reaction"));
    }
    if (id === "reply") Chats.replyTo(props.bot, item);
    if (id === "copy") Clipboard.writeText(text);
  };
  return (
    <ToReply onReply={() => Chats.replyTo(props.bot, props.line.id)}>
      <ContextMenu items={items()} onSelect={act} trigger={props.children} />
    </ToReply>
  );
}

/** Work handed between bots: its header opens the other bot's chat; a long
 * answer folds. */
function Exchange(props: { exchange: ExchangeItem }) {
  const exchange = () => props.exchange;
  const unfolded = signal(false);
  const answered = () => exchange().status !== null;
  return (
    <View class="mx-4 my-2 gap-2 rounded-2xl border border-border bg-card p-4">
      <Button
        onPress={() => nav().push({ name: "chat", bot: exchange().peer, title: exchange().peerName })}
        accessibilityLabel={`${exchange().heading}, open its chat`}
        class="flex-row items-center gap-2 active:opacity-60"
      >
        <Text class="flex-1 text-[13px] font-semibold text-primary">{exchange().heading.toUpperCase()}</Text>
        <Image src={chevronRight} class="size-3" style={{ tintColor: token("primary") }} />
      </Button>
      <If when={exchange().title}>
        {(title) => <Text class="text-[17px] font-semibold text-foreground">{title()}</Text>}
      </If>
      <If when={exchange().status}>
        {(status) => (
          <Text class={`text-[13px] ${exchange().failed ? "text-destructive" : "text-muted-foreground"}`}>
            {status()}
          </Text>
        )}
      </If>
      <Text
        // A received task is its prompt; an answer shows the task in short.
        class={`select-text text-[15px] leading-5 ${answered() ? "line-clamp-2 text-muted-foreground" : "line-clamp-12 text-foreground"}`}
      >
        {exchange().prompt}
      </Text>
      <If when={exchange().answer.trim() !== ""}>
        <View class="gap-2 border-t-[0.5px] border-border pt-2">
          <TextView
            markdown={!unfolded() && exchange().answerFolded ? exchange().answerFolded! : exchange().answer}
            selectable
            classes={replyClasses}
            class="text-[15px] leading-[22px] text-foreground"
          />
          <If when={exchange().answerFolded}>
            <Button onPress={() => unfolded.set(!unfolded())} class="self-start active:opacity-50">
              <Text class="text-[15px] font-semibold text-primary">{unfolded() ? "Show less" : "Show more"}</Text>
            </Button>
          </If>
        </View>
      </If>
    </View>
  );
}

/** Email that woke the bot; a tap reads it. */
function Mail(props: { bot: string; mails: MailItem[] }) {
  return (
    <View class="mx-4 my-2 gap-3 rounded-2xl border border-border bg-card p-4">
      <Text class="text-[13px] font-semibold text-primary">NEW EMAIL</Text>
      {props.mails.map((mail) => (
        <Button
          onPress={() => !mail.gone && nav().push({ name: "mail", bot: props.bot, mail: mail.id, subject: mail.title })}
          accessibilityLabel={`Email ${mail.from.replace(/^From /, "from ")}: ${mail.subject}`}
          class="gap-0.5 active:opacity-60"
        >
          <Text class="line-clamp-1 text-[13px] text-muted-foreground">{mail.from}</Text>
          <Text class="line-clamp-2 text-[15px] font-semibold text-foreground">{mail.subject}</Text>
          <If when={mail.place}>{(place) => <Text class="text-[13px] text-muted-foreground">{place()}</Text>}</If>
        </Button>
      ))}
    </View>
  );
}

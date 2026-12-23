// The selected bot's conversation: its header (Find, the details toggle),
// the transcript at reading width, streaming in, the waits tray and the
// composer. The chat's state is Rust's (`Chats`); this pane shows it.
import {
  type Accessor,
  cleanup,
  computed,
  effect,
  keymap,
  List,
  type ListRef,
  Overlay,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
} from "nsh";
import { BotAvatar, type ChatLine, type ChatState, Chats, type PausedItem, Session } from "else-native";
import { bots } from "else-native/session";
import { useScope } from "else-native/scope";
import { details, finding, focusComposer, loadOlder, newBot, toggleDetails, toggleFind } from "../store";
import { alertProblem } from "../ui/Dialog";
import { Button as BaseButton } from "nsh/base";
import { Button, IconButton, Shortcut } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { controlling } from "../computer";
import { type Bounds, Composer, QuoteEditor } from "./Composer";
import { HandoffBar } from "./HandoffBar";
import { FindBar } from "./FindBar";
import { DiskLine } from "./DiskLine";
import { PauseStrip } from "./PauseStrip";
import { Line } from "./Lines";
import { flash, revealRequest } from "./reveal";
import { Faces } from "./Sidebar";
import { WaitsTray } from "./Waits";
import { keepWarm } from "./warm";

/** What the pane says while no bot is selected, live. */
const noConversation = await Session.noConversation();

const EMPTY: ChatState = {
  status: "loading",
  problem: null,
  lines: [],
  busy: false,
  stop: "hidden",
  notice: null,
  unseenBelow: false,
  composer: {
    sending: false,
    problem: null,
    attachNotice: null,
    files: [],
    uploaded: true,
    removed: null,
    quoteTitle: null,
    quotePreview: null,
    quotes: [],
    quotesLabel: null,
    commented: false,
  },
  paused: null,
};

/** Opens `bot`'s chat while the calling component lives; its state, live.
 * A reply is read once its end shows in the transcript (`Chats.seeing`). */
export function useChat(bot: string): Accessor<ChatState> {
  const chat = useScope(
    () => Chats.openReadWhenSeen(bot),
    (lease) => Chats.state(lease),
    (lease) => Chats.close(lease),
    EMPTY,
  );
  return computed(() => {
    const problem = chat.failed();
    return problem ? { ...EMPTY, status: "failed", problem } : chat.state();
  });
}

export function Conversation(props: { bot: string }) {
  const chat = useChat(props.bot);
  // The chat stays open after switching away, to show at once again; its
  // transcript is no longer in view.
  keepWarm(props.bot);
  cleanup(() => Chats.seeing(props.bot, false).catch(() => {}));
  const record = computed(() => bots().find((b) => b.id === props.bot));
  const name = () => record()?.name ?? "";
  return (
    <View class="flex-1 bg-background">
      <View class="h-14 flex-row items-center gap-2.5 border-b border-border pr-3 pl-5">
        <If when={record()}>
          {(bot) => <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={28} live working={bot().busy} />}
        </If>
        <View class="flex-1">
          <Text role="header" class="line-clamp-1 text-base font-semibold text-foreground">
            {name()}
          </Text>
          {/* Where it stands, after the faces of the bots it waits on, as in the GPUI app. */}
          <View class="min-w-0 flex-row items-center gap-1">
            <If when={(record()?.waitingOn.length ?? 0) > 0}>
              <Faces faces={record()!.waitingOn} />
            </If>
            <Text class="min-w-0 flex-1 line-clamp-1 text-xs text-muted-foreground">{record()?.headerStatus ?? ""}</Text>
          </View>
        </View>
        {/* While the details show, these sit in their header, as in the GPUI app. */}
        <If when={!details()}>
          <IconButton icon="search" label="Find in conversation" shortcut="mod+f" selected={finding()} onPress={toggleFind} />
          <IconButton
            icon="panel-right"
            label="Show bot details"
            shortcut="mod+shift+b"
            onPress={toggleDetails}
            testID="toggle-details"
          />
        </If>
      </View>
      <View class="relative flex-1">
        <If
          when={chat().status === "ready"}
          else={
            <View class="flex-1 items-center justify-center px-6">
              <Text class="text-center text-[13px] text-muted-foreground">
                {chat().status === "failed" ? (chat().problem ?? "") : "Loading…"}
              </Text>
            </View>
          }
        >
          <Transcript
            bot={props.bot}
            lines={chat().lines}
            unseenBelow={chat().unseenBelow}
            paused={chat().paused}
          />
        </If>
        {/* Floats over the transcript's top right, as in the GPUI app. */}
        <If when={finding()}>
          <FindBar bot={props.bot} />
        </If>
      </View>
      <If when={chat().notice}>
        {(notice) => (
          <View class="items-center px-6 pb-1">
            <Text class="text-center text-xs text-destructive">{notice()}</Text>
          </View>
        )}
      </If>
      <PauseStrip />
      <DiskLine />
      <WaitsTray bot={props.bot} name={name()} />
      <HandoffBar bot={props.bot} name={name()} />
      <Composer bot={props.bot} state={chat()} />
    </View>
  );
}

/** A selection inside one message, which Cite quotes. */
type Selection = { text: string; item: string; bounds: Bounds | null };

function Transcript(props: {
  bot: string;
  lines: ChatLine[];
  unseenBelow: boolean;
  paused?: PausedItem | null;
}) {
  let list: ListRef | undefined;
  let frame: ViewRef | undefined;
  let texts: ViewRef | undefined;
  // A selection inside one message offers Cite once the drag ends, as in
  // the GPUI app; Cite (or Primary+Shift+C) opens the comment editor below
  // it, and Save cites the passage in the next message.
  const offered = signal<Selection | null>(null);
  const citing = signal<Selection | null>(null);
  const select = (e: {
    text: string;
    pageBounds?: Bounds;
    anchor?: { key: string | number };
    focus?: { key: string | number };
    dragging: boolean;
  }) => {
    const key = e.anchor?.key;
    const line = key !== undefined && e.focus?.key === key ? props.lines.find((l) => l.key === key) : undefined;
    const quotable = line && !line.unsent && (line.kind === "bot" || line.kind === "owner") && e.text.trim() !== "";
    offered.set(quotable && !e.dragging ? { text: e.text, item: line.id, bounds: e.pageBounds ?? null } : null);
  };
  const cite = () => {
    const selection = offered();
    if (!selection) return;
    offered.set(null);
    citing.set(selection);
  };
  const saveCite = (comment: string) => {
    const selection = citing();
    citing.set(null);
    // The passage shows as cited now: the selection goes, or the transcript
    // takes the focus back with it on Linux.
    texts?.clearSelection();
    focusComposer();
    if (!selection) return;
    Chats.cite(props.bot, selection.item, selection.text, comment).catch(alertProblem("Couldn't cite this passage"));
  };
  // The lines in view, so the paused strip steps aside while a card it
  // waits on shows.
  // Kept by place, as the list reports only places that come into view or
  // leave it: a card that takes the typing line's place is in view too.
  const shown = signal<{ first: number; last: number } | null>(null);
  const waitingShows = computed(() => {
    const range = shown();
    const keys = props.paused?.keys;
    if (!range || !keys) return false;
    return props.lines.slice(range.first, range.last + 1).some((line) => keys.includes(line.key));
  });
  const jump = () => {
    const key = props.paused?.keys[0];
    const index = props.lines.findIndex((line) => line.key === key);
    if (index >= 0) list?.scrollToIndex({ index, viewPosition: 0, animated: true });
  };
  // Find asked for a message Rust has made part of the transcript: bring it
  // near the middle and flash it.
  effect(() => {
    const asked = revealRequest();
    if (!asked || asked.bot !== props.bot) return;
    const index = untracked(() => props.lines.findIndex((line) => line.id === asked.item));
    if (index < 0 || !list) return;
    list.scrollToIndex({ index, viewPosition: 0.4, animated: true });
    flash(asked.item);
  });
  return (
    <View
      ref={(view: ViewRef) => {
        frame = view;
      }}
      class="flex-1"
    >
      <View
        ref={(view: ViewRef) => {
          texts = view;
        }}
        selectable
        onSelectionChange={select}
        class="flex-1"
      >
        <If when={!controlling()}>
          <PassageKeys onCite={cite} />
        </If>
        <List
          ref={(node: ListRef) => {
            list = node;
          }}
          each={props.lines}
          keyExtractor={(line) => line.key}
          estimatedItemSize={80}
          initialScrollAtEnd
          alignment="bottom"
          maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 80 }}
          onLoadMoreAtStart={() => loadOlder(props.bot)}
          onViewableItemsChange={({ viewableItems, changed }) => {
            // The hairline after the latest reply: its reply's end is in view.
            const end = changed.find((token) => token.key === "end");
            if (end) Chats.seeing(props.bot, end.isViewable).catch(() => {});
            const first = viewableItems[0];
            const last = viewableItems.at(-1);
            shown.set(first && last ? { first: first.index, last: last.index } : null);
          }}
          class="flex-1"
          contentClass="py-4"
          empty={
            <View class="items-center py-16">
              <Text class="text-[13px] text-muted-foreground">No messages yet. Say hello.</Text>
            </View>
          }
        >
          {(line) => (
            <View class="w-full items-center px-6">
              <View class="w-full max-w-[760px]">
                <Line bot={props.bot} line={line()} />
              </View>
            </View>
          )}
        </List>
        {/* An unread reply ends below the view: go down to it, as the GPUI
            app offers. */}
        <If when={props.unseenBelow}>
          <View class="absolute right-0 bottom-3 left-0 items-center">
            <BaseButton
              onPress={() => list?.scrollToEnd({ animated: true })}
              accessibilityLabel="New messages"
              class="h-7 cursor-pointer flex-row items-center gap-1.5 rounded-full bg-primary px-3 shadow-md hover:bg-primary-hover"
            >
              <Icon name="chevron-down" tone="on-primary" size="xs" />
              <Text class="text-xs font-medium text-primary-foreground">New messages</Text>
            </BaseButton>
          </View>
        </If>
      </View>
      <If when={offered()?.bounds}>
        {(bounds) => (
          <Overlay
            anchor={bounds()}
            placement="top"
            align="start"
            offset={8}
            margin={8}
            onPressOutside={() => offered.set(null)}
            class="flex-row rounded-(--radius-lg) border border-border bg-popover p-0.5 shadow-lg"
          >
            <BaseButton
              onPress={cite}
              accessibilityLabel="Cite"
              class="h-7 cursor-pointer flex-row items-center gap-1.5 rounded-(--radius) px-2.5 hover:bg-hover"
            >
              <Icon name="pencil" tone="muted" size="xs" />
              <Text class="text-[13px] font-medium text-foreground">Cite</Text>
              <Shortcut keys="mod+shift+c" />
            </BaseButton>
          </Overlay>
        )}
      </If>
      <If when={citing()}>
        {(selection) => (
          <QuoteEditor
            anchor={selection().bounds ?? frame!}
            placement="bottom"
            text={selection().text.trim()}
            excerpt={selection().text.trim().split(/\s+/).join(" ")}
            comment=""
            onSave={saveCite}
            onCancel={() => {
              citing.set(null);
              focusComposer();
            }}
          />
        )}
      </If>
      <If when={props.paused && !waitingShows() ? props.paused : null}>
        {(paused) => <PausedBar paused={paused()} onJump={jump} />}
      </If>
    </View>
  );
}

/** While the bot waits on the owner and no card it waits on shows: "Ada is
 * paused · waiting on your answer", and Jump to the card. */
function PausedBar(props: { paused: PausedItem; onJump: () => void }) {
  return (
    <View class="w-full items-center px-6 pb-1">
      <View
        accessibilityLiveRegion="polite"
        class="w-full max-w-[760px] flex-row items-center gap-3 rounded-(--radius) bg-warning/12 px-3 py-1.5"
      >
        <Icon name="circle-question-mark" tone="warning" size="xs" />
        <View class="flex-1 flex-row items-center gap-1.5">
          <Text class="text-sm font-semibold text-foreground">{props.paused.title}</Text>
          <Text class="line-clamp-1 flex-1 text-sm text-muted-foreground">{props.paused.detail}</Text>
        </View>
        <Button label={props.paused.jump} icon="chevron-down" size="sm" variant="ghost" onPress={props.onJump} />
      </View>
    </View>
  );
}

/** The pane while no bot is selected, as the GPUI app has it: what the
 * connection allows, and Create bot once the list is in. */
export function NoConversation() {
  return (
    <View class="flex-1 items-center justify-center gap-3 bg-background">
      <Text class="text-sm text-muted-foreground">{noConversation().message}</Text>
      <If when={noConversation().create}>
        <Button label="Create bot" variant="primary" onPress={newBot} testID="empty-create" />
      </If>
    </View>
  );
}

/** Primary+Shift+C cites the selection, while the keys are the app's. */
function PassageKeys(props: { onCite: () => void }) {
  keymap.bind("mod+shift+c", () => props.onCite(), { when: "always" });
  return null;
}

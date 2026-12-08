// One bot's chat: the transcript as bubbles, the bot's replies as Markdown
// that streams in, the cards it waits on, and the composer. The chat's state
// is Rust's (`else-native`'s `Chats`); this page shows it and calls its
// actions.
import { type Accessor, cleanup, computed, keyboardFrame, List, signal, Text, View } from "nsh";
import { AlertDialog, Button, NavPage } from "nsh/base";
import { type ChatLine, type ChatState, Chats, BotAvatar } from "else-native";
import { bots } from "else-native/session";
import { Composer } from "../components/Composer";
import { Line } from "../components/Lines";
import { WaitsTray } from "../components/Waits";
import { nav } from "../nav";

const EMPTY: ChatState = {
  status: "loading",
  problem: null,
  lines: [],
  busy: false,
  composer: {
    sending: false,
    problem: null,
    attachNotice: null,
    files: [],
    uploaded: true,
    quoteTitle: null,
    quotePreview: null,
  },
};

/** Opens `bot`'s chat while the calling component lives; its state, live. */
export function useChat(bot: string): Accessor<ChatState> {
  // The Rust accessor arrives as a Promise; the state follows it from then.
  const reader = signal<Accessor<ChatState> | null>(null);
  const failed = signal<string | null>(null);
  Chats.open(bot)
    .then(() => Chats.state(bot))
    .then((read) => reader.set(read))
    .catch((error) => failed.set(error instanceof Error ? error.message : String(error)));
  cleanup(() => Chats.close(bot));
  return computed(() => {
    const problem = failed();
    if (problem) return { ...EMPTY, status: "failed", problem };
    return reader()?.() ?? EMPTY;
  });
}

export function Chat(props: { bot: string; title: string }) {
  const chat = useChat(props.bot);
  // Follows a rename and a new avatar; what it opened with until the list
  // has the bot.
  const record = computed(() => bots().find((b) => b.id === props.bot));
  const title = () => record()?.name ?? props.title;
  return (
    <NavPage
      title={title()}
      headerLargeTitle={false}
      headerTitle={
        <Button
          onPress={() => nav().push({ name: "details", bot: props.bot })}
          accessibilityLabel={`${title()}, Details`}
          class="flex-row items-center gap-2 active:opacity-60"
        >
          <If when={record()}>
            {(bot) => <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={28} />}
          </If>
          <Text class="line-clamp-1 text-[17px] font-semibold text-foreground">{title()}</Text>
        </Button>
      }
      ios={{
        headerRightItems: [
          {
            key: "search",
            symbol: "magnifyingglass",
            label: "Search",
            onPress: () => nav().push({ name: "search", bot: props.bot }),
          },
        ],
      }}
    >
      <View class="flex-1 bg-chat" style={{ paddingBottom: keyboardFrame().height }}>
        <View class="flex-1">
          <If
            when={chat().status === "ready"}
            else={
              <View class="flex-1 items-center justify-center px-6">
                <Text class="text-center text-[15px] text-muted-foreground">
                  {chat().status === "failed" ? (chat().problem ?? "") : "Loading…"}
                </Text>
              </View>
            }
          >
            <Transcript bot={props.bot} lines={chat().lines} />
          </If>
        </View>
        <WaitsTray bot={props.bot} name={props.title} />
        <Composer bot={props.bot} state={chat()} />
      </View>
    </NavPage>
  );
}

function Transcript(props: { bot: string; lines: ChatLine[] }) {
  return (
    <List
      each={props.lines}
      keyExtractor={(line) => line.key}
      estimatedItemSize={80}
      initialScrollAtEnd
      alignment="bottom"
      maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 80 }}
      onLoadMoreAtStart={() => Chats.loadOlder(props.bot)}
      keyboardDismissMode="interactive"
      keyboardShouldPersistTaps="handled"
      class="flex-1"
      contentClass="py-3"
    >
      {(line) => <Line bot={props.bot} line={line()} />}
    </List>
  );
}

/** Shows what went wrong in an alert titled `title`. */
export function showError(title: string) {
  return (error: unknown) => {
    const description = error instanceof Error ? error.message : String(error);
    AlertDialog.show({ title, description, actions: [{ id: "ok", label: "OK", role: "cancel" }] });
  };
}

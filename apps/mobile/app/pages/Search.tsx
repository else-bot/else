// Searching one bot's chat: the server's matches, newest first, each with
// who wrote it and its text; a tap shows the message among its neighbours,
// as iOS Messages shows a search result in context. The search is Rust's
// (`else-native`'s `Search`); these pages show it.
import { type Accessor, cleanup, computed, List, Scroll, signal, Text, View } from "nsh";
import { Input, NavPage } from "nsh/base";
import { type ContextMessage, type MatchView, Search, type SearchView } from "else-native";
import { Footnote, Group, Section, separated } from "../components/Grouped";
import { nav } from "../nav";

const IDLE: SearchView = { note: "Search this chat's messages.", header: null, matches: [], footer: null };

/** Opens a search of `bot`'s chat while the calling component lives; what
 * it shows, live. */
function useSearch(bot: string): Accessor<SearchView> {
  const reader = signal<Accessor<SearchView> | null>(null);
  const failed = signal<string | null>(null);
  Search.open(bot)
    .then(() => Search.view(bot))
    .then((read) => reader.set(read))
    .catch((error) => failed.set(error instanceof Error ? error.message : String(error)));
  cleanup(() => Search.close(bot));
  return computed(() => {
    const problem = failed();
    if (problem) return { ...IDLE, note: problem };
    return reader()?.() ?? IDLE;
  });
}

export function ChatSearch(props: { bot: string }) {
  const view = useSearch(props.bot);
  const query = signal("");
  return (
    <NavPage title="Search" headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background" keyboardDismissMode="interactive">
        <View class="gap-4 py-4">
          <Group>
            <Input
              value={query()}
              onChange={({ value }) => query.set(value)}
              placeholder="Search"
              autoFocus
              autoCapitalize="none"
              returnKeyType="search"
              onSubmit={() => Search.find(props.bot, query())}
              accessibilityLabel="Search this chat"
              class="min-h-11 px-4 text-[17px] text-foreground"
            />
          </Group>
          <If
            when={view().note}
            else={
              <Section title={view().header} footer={view().footer}>
                <View>
                  {separated(
                    view().matches.map((found) => (
                      <View
                        role="button"
                        onPress={() => nav().push({ name: "match", bot: props.bot, item: found.item, seq: found.seq })}
                        class="gap-0.5 px-4 py-[11px] active:bg-muted"
                      >
                        <Text class="text-[13px] font-semibold text-muted-foreground">{found.title}</Text>
                        <Text class="line-clamp-3 text-[15px] leading-5 text-foreground">{found.snippet}</Text>
                      </View>
                    )),
                  )}
                </View>
              </Section>
            }
          >
            {(note) => <Footnote>{note()}</Footnote>}
          </If>
        </View>
      </Scroll>
    </NavPage>
  );
}

type Loaded = { kind: "loading" } | { kind: "failed"; message: string } | { kind: "shown"; view: MatchView };

/** The match among its neighbours, the match ringed. */
export function Match(props: { bot: string; item: string; seq: number }) {
  const loaded = signal<Loaded>({ kind: "loading" });
  Search.context(props.bot, props.item, props.seq).then(
    (view) => loaded.set({ kind: "shown", view }),
    (error) => loaded.set({ kind: "failed", message: error instanceof Error ? error.message : String(error) }),
  );
  const shown = computed(() => {
    const now = loaded();
    return now.kind === "shown" ? now.view : null;
  });
  return (
    <NavPage title="Match" headerLargeTitle={false}>
      <View class="flex-1 bg-chat">
        <If
          when={shown()}
          else={
            <View class="py-4">
              <Footnote>{(() => {
                const now = loaded();
                return now.kind === "failed" ? now.message : "Loading…";
              })()}</Footnote>
            </View>
          }
        >
          {(view) => (
            <List
              each={view().messages}
              keyExtractor={(message) => message.id}
              estimatedItemSize={80}
              initialScrollIndex={view().at}
              class="flex-1"
              contentClass="pt-3 pb-3"
            >
              {(message) => (
                <View class="py-1">
                  <Message message={message()} />
                </View>
              )}
            </List>
          )}
        </If>
      </View>
    </NavPage>
  );
}

/** One message of the context: the owner's on the right, the rest on the
 * left, the match ringed. */
function Message(props: { message: ContextMessage }) {
  const message = () => props.message;
  const fill = () => (message().owner ? "bubble-owner" : "bubble-bot");
  return (
    <View class={`w-full px-4 ${message().owner ? "items-end" : "items-start"}`}>
      <View
        class={`max-w-[85%] rounded-[18px] border-2 px-3.5 py-2 bg-${fill()} ${
          message().matched ? "border-warning" : `border-${fill()}`
        }`}
      >
        <Text class={`select-text text-base leading-[21px] ${message().owner ? "text-white" : "text-foreground"}`}>
          {message().text}
        </Text>
      </View>
    </View>
  );
}

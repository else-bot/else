// Find in the conversation (Primary+F): a field under the header, then the
// messages that match, newest first; pressing one goes to it in the
// transcript, which loads the messages around it first.
// The search is Rust's (`Search`); Escape closes the bar.
import { type Accessor, computed, keymap, Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton, Input } from "nsh/base";
import { Chats, Search, type SearchMatch, type SearchView } from "else-native";
import { message, useScope } from "else-native/scope";
import { controlling } from "../computer";
import { closeFind } from "../store";
import { revealMessage } from "./reveal";
import { IconButton } from "../ui/Button";
import { modalShown } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { Note, Problem, SectionLabel } from "../ui/Text";

const IDLE: SearchView = { note: "Search this conversation's messages.", header: null, matches: [], footer: null };

function useSearch(bot: string): { view: Accessor<SearchView> } {
  const search = useScope(
    () => Search.open(bot),
    (lease) => Search.view(lease),
    (lease) => Search.close(lease),
    IDLE,
  );
  return {
    view: computed(() => {
      const problem = search.failed();
      return problem ? { ...IDLE, note: problem } : search.state();
    }),
  };
}

/** The match the transcript is going to: loading the messages around it, or why that failed. */
type Going = { kind: "loading"; item: string } | { kind: "failed"; item: string; problem: string } | { kind: "shown"; item: string };

export function FindBar(props: { bot: string }) {
  const { view } = useSearch(props.bot);
  const query = signal("");
  const going = signal<Going | null>(null);
  // The transcript loads the messages around a match it has not loaded,
  // then scrolls to it and flashes it.
  const show = (found: SearchMatch) => {
    going.set({ kind: "loading", item: found.item });
    Chats.reveal(props.bot, found.item, found.seq).then(
      () => {
        going.set({ kind: "shown", item: found.item });
        revealMessage(props.bot, found.item);
      },
      (error) => going.set({ kind: "failed", item: found.item, problem: message(error) }),
    );
  };
  return (
    <View class="border-b border-border bg-card">
      <If when={!controlling() && !modalShown()}>
        <FindKeys />
      </If>
      <View class="flex-row items-center gap-2 px-5 py-2">
        <Icon name="search" tone="muted" />
        <Input
          value={query()}
          onChange={({ value }) => query.set(value)}
          onSubmit={() => {
            going.set(null);
            Search.find(props.bot, query());
          }}
          submitBehavior="submit"
          placeholder="Find in conversation"
          autoFocus
          autoCapitalize="none"
          accessibilityLabel="Find in conversation"
          class="h-7 flex-1 text-[13px] text-foreground"
        />
        <IconButton icon="x" size="sm" label="Close find" onPress={closeFind} />
      </View>
      <Scroll class="max-h-[280px]" contentClass="px-5 pb-3 gap-1">
        {() => {
          const now = view();
          if (now.note) return <Note text={now.note} />;
          return (
            <View class="gap-1">
              <If when={now.header}>{(header) => <SectionLabel text={header()} />}</If>
              {now.matches.map((found) => (
                <BaseButton
                  onPress={() => show(found)}
                  accessibilityLabel={`${found.title}: ${found.snippet}`}
                  class={`cursor-pointer gap-0.5 rounded-(--radius) px-2 py-1.5 hover:bg-hover ${
                    going()?.item === found.item ? "bg-selected" : ""
                  }`}
                >
                  <Text class="text-[11px] font-semibold text-muted-foreground">
                    {going()?.item === found.item && going()?.kind === "loading" ? `${found.title} · Loading…` : found.title}
                  </Text>
                  <Text class="line-clamp-2 text-[13px] leading-[18px] text-foreground">{found.snippet}</Text>
                  <If when={(() => { const g = going(); return g?.kind === "failed" && g.item === found.item ? g.problem : null; })()}>
                    {(problem) => <Problem text={problem()} />}
                  </If>
                </BaseButton>
              ))}
              <If when={now.footer}>{(footer) => <Note text={footer()} />}</If>
            </View>
          );
        }}
      </Scroll>
    </View>
  );
}

/** Escape closes the bar, while the keys are the app's and no dialog shows. */
function FindKeys() {
  keymap.bind("escape", closeFind, { when: "always" });
  return null;
}

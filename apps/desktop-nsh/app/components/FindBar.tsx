// Find in the conversation (Primary+F): a field under the header, then the
// messages that match, newest first; a match shows among its neighbours.
// The search is Rust's (`Search`); Escape closes the bar.
import { type Accessor, computed, keymap, Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton, Input } from "nsh/base";
import { type MatchView, Search, type SearchMatch, type SearchView } from "else-native";
import { message, useScope } from "else-native/scope";
import { closeFind } from "../store";
import { IconButton } from "../ui/Button";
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

type Context = { kind: "loading" } | { kind: "failed"; problem: string } | { kind: "shown"; view: MatchView };

export function FindBar(props: { bot: string }) {
  const { view } = useSearch(props.bot);
  const query = signal("");
  const context = signal<Context | null>(null);
  keymap.bind("escape", closeFind, { when: "always" });
  const show = (found: SearchMatch) => {
    context.set({ kind: "loading" });
    Search.context(props.bot, found.item, found.seq).then(
      (shown) => context.set({ kind: "shown", view: shown }),
      (error) => context.set({ kind: "failed", problem: message(error) }),
    );
  };
  return (
    <View class="border-b border-border bg-card">
      <View class="flex-row items-center gap-2 px-5 py-2">
        <Icon name="search" tone="muted" />
        <Input
          value={query()}
          onChange={({ value }) => query.set(value)}
          onSubmit={() => {
            context.set(null);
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
          const shown = context();
          if (shown) return <MatchContext context={shown} onBack={() => context.set(null)} />;
          const now = view();
          if (now.note) return <Note text={now.note} />;
          return (
            <View class="gap-1">
              <If when={now.header}>{(header) => <SectionLabel text={header()} />}</If>
              {now.matches.map((found) => (
                <BaseButton
                  onPress={() => show(found)}
                  accessibilityLabel={`${found.title}: ${found.snippet}`}
                  class="cursor-pointer gap-0.5 rounded-(--radius) px-2 py-1.5 hover:bg-hover"
                >
                  <Text class="text-[11px] font-semibold text-muted-foreground">{found.title}</Text>
                  <Text class="line-clamp-2 text-[13px] leading-[18px] text-foreground">{found.snippet}</Text>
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

/** A match among its neighbours, the match ringed. */
function MatchContext(props: { context: Context; onBack: () => void }) {
  return (
    <View class="gap-2">
      <BaseButton onPress={props.onBack} class="cursor-pointer flex-row items-center gap-1 self-start">
        <Icon name="chevron-left" tone="primary" size="xs" />
        <Text class="text-xs font-medium text-primary">All matches</Text>
      </BaseButton>
      {(() => {
        const now = props.context;
        if (now.kind === "loading") return <Note text="Loading…" />;
        if (now.kind === "failed") return <Problem text={now.problem} />;
        return (
          <View class="gap-1.5">
            {now.view.messages.map((shown) => (
              <View class={`w-full ${shown.owner ? "items-end" : "items-start"}`}>
                <View
                  class={`max-w-[85%] rounded-(--radius-lg) border px-3 py-1.5 ${
                    shown.owner ? "bg-bubble-owner" : "bg-background"
                  } ${shown.matched ? "border-warning" : "border-border"}`}
                >
                  <Text class="select-text text-[13px] leading-[18px] text-foreground">
                    {shown.text}
                  </Text>
                </View>
              </View>
            ))}
          </View>
        );
      })()}
    </View>
  );
}

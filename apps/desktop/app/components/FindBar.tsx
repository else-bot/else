// Find in the conversation (Primary+F), as the GPUI app has it: a small
// field floating at the top right of the transcript, how many matches the
// server counted ("2 of 5"), and ↑ and ↓ to the older and newer match.
// Enter walks to the next older match and Shift+Enter back, while the
// field has the focus; Escape closes it. Each match the field moves to is
// brought into the transcript (which loads the messages around it first)
// and flashed, and every match in the transcript is marked (`findMarks`).
// The search is Rust's (`Search`).
import { cleanup, computed, effect, keymap, signal, Text, untracked, View } from "nsh";
import { Input } from "nsh/base";
import { Chats, type FindTarget, type FindView, Search } from "else-native";
import { message, useScope } from "else-native/scope";
import { controlling } from "../computer";
import { closeFind, focusComposer } from "../store";
import { shareFind } from "./findMarks";
import { revealMessage } from "./reveal";
import { IconButton } from "../ui/Button";
import { alertProblem, modalShown } from "../ui/Dialog";
import { Icon } from "../ui/Icon";

const IDLE: FindView = { label: "", canStep: false, target: null, query: null };

/** How long typing must pause before the search runs. */
const DEBOUNCE_MS = 150;

export function FindBar(props: { bot: string }) {
  const bot = props.bot;
  const scope = useScope(
    () => Search.open(bot),
    (lease) => Search.finding(lease),
    (lease) => Search.close(lease),
    IDLE,
  );
  const view = computed<FindView>(() => (scope.failed() ? { ...IDLE, label: "Search failed" } : scope.state()));
  cleanup(shareFind(bot, view));
  const query = signal("");
  const focused = signal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  cleanup(() => clearTimeout(timer));
  const changed = (value: string) => {
    query.set(value);
    clearTimeout(timer);
    timer = setTimeout(() => Search.locate(bot, value).catch(() => {}), DEBOUNCE_MS);
  };
  const step = (older: boolean) => Search.step(bot, older).catch(() => {});
  // Each match the field moves to: the transcript loads the messages
  // around it when it has not, then brings it near the middle and flashes it.
  effect(() => {
    const target = view().target;
    if (target) untracked(() => show(bot, target, () => view().target));
  });
  const close = () => {
    closeFind();
    focusComposer();
  };
  return (
    <View
      testID="find-bar"
      class="absolute top-2 right-5 flex-row items-center gap-1 rounded-(--radius-lg) border border-border bg-popover p-1 shadow-md"
    >
      <If when={!controlling() && !modalShown()}>
        <FindKeys focused={focused()} onStep={step} onClose={close} />
      </If>
      <View class="h-7 w-[220px] flex-row items-center gap-1.5 rounded-(--radius) border border-input bg-background px-2">
        <Icon name="search" tone="muted" size="sm" />
        <Input
          value={query()}
          onChange={({ value }) => changed(value)}
          onFocus={() => focused.set(true)}
          onBlur={() => focused.set(false)}
          placeholder="Find in conversation"
          autoFocus
          autoCapitalize="none"
          autoCorrect={false}
          accessibilityLabel="Find in conversation"
          testID="find-input"
          class="h-6 flex-1 text-[13px] text-popover-foreground"
        />
      </View>
      <Text class="min-w-[72px] px-1 text-xs text-muted-foreground" testID="find-count">
        {view().label}
      </Text>
      <IconButton icon="chevron-up" size="sm" label="Older match" disabled={!view().canStep} onPress={() => step(true)} />
      <IconButton icon="chevron-down" size="sm" label="Newer match" disabled={!view().canStep} onPress={() => step(false)} />
      <IconButton icon="x" size="sm" label="Close find" onPress={close} />
    </View>
  );
}

/** Loads and shows `target`, unless the field has moved on by the time
 * its messages load: a later step or search shows its own. */
function show(bot: string, target: FindTarget, current: () => FindTarget | null | undefined) {
  const still = () => {
    const now = untracked(current);
    return now?.item === target.item && now.step === target.step;
  };
  Chats.reveal(bot, target.item, target.seq).then(
    () => still() && revealMessage(bot, target.item),
    (error) => still() && alertProblem("Couldn't load that message")(message(error)),
  );
}

/** Escape closes the field while the keys are the app's and no dialog
 * shows; Enter and Shift+Enter step through the matches while it has the
 * focus. */
function FindKeys(props: { focused: boolean; onStep: (older: boolean) => void; onClose: () => void }) {
  keymap.bind("escape", props.onClose, { when: "always" });
  return (
    <If when={props.focused}>
      <StepKeys onStep={props.onStep} />
    </If>
  );
}

function StepKeys(props: { onStep: (older: boolean) => void }) {
  keymap.bind("enter", () => props.onStep(true), { when: "always", overFocused: true });
  keymap.bind("shift+enter", () => props.onStep(false), { when: "always", overFocused: true });
  return null;
}

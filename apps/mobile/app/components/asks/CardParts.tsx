// The parts every owner card is drawn from (`AskCard` and the skill,
// connection and social cards): its frame, its heading, why its last
// request failed, and its buttons.
import { Text, View } from "nsh";
import { Button } from "nsh/base";
import type { AskItem } from "else-native";

/** A card's frame: rounded, on the card color, with a hairline edge. */
export function Frame(props: { children: ReturnType<typeof View> | ReturnType<typeof View>[] }) {
  return <View class="mx-4 my-2 gap-3 rounded-2xl border border-border bg-card p-4">{props.children}</View>;
}

export function Eyebrow(props: { label: string }) {
  return <Text class="text-[13px] font-semibold text-warning">{props.label}</Text>;
}

export function Title(props: { text: string }) {
  return <Text class="text-[17px] leading-[22px] font-semibold text-foreground">{props.text}</Text>;
}

/** Why the card's last request did not go through. */
export function Failure(props: { ask: AskItem }) {
  return (
    <If when={props.ask.problem}>
      {(message) => <Text class="text-[13px] leading-[18px] text-destructive">{message()}</Text>}
    </If>
  );
}

export type Fill = "prominent" | "prominent-destructive" | "plain" | "plain-destructive";

/** A full-width button: filled for the main action, plain for the others,
 * red for one that cannot be undone. Disabled, screen readers say it is
 * dimmed. */
export function CardButton(props: { label: string; fill: Fill; enabled?: boolean; onPress: () => void }) {
  const filled = () => props.fill.startsWith("prominent");
  const destructive = () => props.fill.endsWith("destructive");
  const background = () => (filled() ? (destructive() ? "bg-destructive" : "bg-primary") : "bg-muted");
  const color = () => (filled() ? "text-primary-foreground" : destructive() ? "text-destructive" : "text-primary");
  return (
    <Button
      onPress={props.onPress}
      disabled={props.enabled === false}
      class={`min-h-11 flex-1 items-center justify-center rounded-xl px-3 active:opacity-70 disabled:opacity-45 ${background()}`}
    >
      <Text class={`text-center text-[17px] font-semibold ${color()}`}>{props.label}</Text>
    </Button>
  );
}

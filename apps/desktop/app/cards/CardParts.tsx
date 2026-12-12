// The parts every owner card is drawn from (`AskCard` and the skill,
// connection and social cards): its frame, its heading, why its last
// request failed, and its buttons.
import { type JSX, Text, View } from "nsh";
import { Button, type ButtonVariant } from "../ui/Button";
import type { AskItem } from "else-native";

/** A card's frame: a raised, rounded panel with a hairline edge. */
export function Frame(props: { children: JSX.Element }) {
  return <View class="my-2 gap-3 rounded-(--radius-lg) border border-border bg-card p-4">{props.children}</View>;
}

export function Eyebrow(props: { label: string }) {
  return <Text class="text-[11px] font-semibold tracking-wide text-warning">{props.label}</Text>;
}

export function Title(props: { text: string }) {
  return <Text class="text-sm leading-5 font-semibold text-foreground">{props.text}</Text>;
}

/** Why the card's last request did not go through. */
export function Failure(props: { ask: AskItem }) {
  return (
    <If when={props.ask.problem}>
      {(message) => <Text class="text-xs leading-[18px] text-destructive">{message()}</Text>}
    </If>
  );
}

export type Fill = "prominent" | "prominent-destructive" | "plain" | "plain-destructive";

const VARIANTS: Record<Fill, ButtonVariant> = {
  prominent: "primary",
  "prominent-destructive": "destructive",
  plain: "secondary",
  "plain-destructive": "quiet-destructive",
};

/** A card's action: filled for the main one, quiet for the others, red for
 * one that cannot be undone. */
export function CardButton(props: { label: string; fill: Fill; enabled?: boolean; onPress: () => void }) {
  return (
    <Button
      label={props.label}
      variant={VARIANTS[props.fill] ?? "secondary"}
      disabled={props.enabled === false}
      onPress={props.onPress}
    />
  );
}

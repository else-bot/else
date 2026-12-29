// The parts every owner card is drawn from (`AskCard` and the skill,
// connection and social cards): its frame, its heading, why its last
// request failed, and its buttons.
import { type JSX, Text, View } from "nsh";
import { TextView } from "nsh/base";
import { Button, type ButtonVariant } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import type { AskItem, ContextItem } from "else-native";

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
export function CardButton(props: {
  label: string;
  fill: Fill;
  enabled?: boolean;
  /** Its key, shown beside the label (`"mod+enter"`). */
  shortcut?: string;
  onPress: () => void;
}) {
  return (
    <Button
      label={props.label}
      shortcut={props.shortcut}
      variant={VARIANTS[props.fill] ?? "secondary"}
      disabled={props.enabled === false}
      onPress={props.onPress}
    />
  );
}

/** An action card's heading, as the GPUI card draws it: its icon inline
 * with the title, what it acts on under it, and a tag for a fact nothing
 * else on screen says ("Hard to undo"). */
export function Heading(props: { icon: IconName; title: string; source?: string; tag?: string }) {
  return (
    <View class="flex-row items-start gap-3">
      <View class="h-[22px] justify-center">
        <Icon name={props.icon} tone="muted" size="md" />
      </View>
      <View class="flex-1 gap-0.5">
        <Text class="text-[15px] leading-[22px] font-semibold text-foreground">{props.title}</Text>
        <If when={props.source}>
          {(source) => <Text class="text-[13px] leading-5 text-muted-foreground">{source()}</Text>}
        </If>
      </View>
      <If when={props.tag}>
        {(tag) => (
          <View class="rounded-(--radius) bg-warning/10 px-2 py-0.5">
            <Text class="text-xs text-warning">{tag()}</Text>
          </View>
        )}
      </If>
    </View>
  );
}

/** Quiet helper text inside a card. */
export function Note(props: { text: string }) {
  return <Text class="text-xs leading-[18px] text-muted-foreground">{props.text}</Text>;
}

/** How a card's formatted context looks: code on a quiet fill, as in replies. */
const contextClasses = {
  root: "gap-2",
  codeBlock: "rounded-(--radius) bg-muted",
  codeBlockCode: "px-3 py-2.5 text-[13px] leading-5",
};

/** A card's context: formatted when its light markup allows, else its exact
 * characters. */
export function CardContext(props: { context: ContextItem; muted?: boolean }) {
  const tone = () => (props.muted ? "text-muted-foreground" : "text-foreground");
  return (
    <If
      when={props.context.markdown}
      else={<Text class={`select-text text-sm leading-[21px] ${tone()}`}>{props.context.text}</Text>}
    >
      {(markdown) => (
        <TextView markdown={markdown()} selectable classes={contextClasses} class={`w-full text-sm leading-[21px] ${tone()}`} />
      )}
    </If>
  );
}

/** Whether a paste holds a line break before its end: a value such as a
 * private key, kept whole and hidden. */
export function isMultiline(text: string) {
  return /[\r\n]/.test(text.replace(/[\r\n]+$/, ""));
}

/** "Pasted 3 lines (1.2 kB…)": the count only, never the value. */
export function pastedLabel(text: string) {
  let bytes = 0;
  for (const c of text) {
    const code = c.codePointAt(0)!;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  const lines = text.replace(/[\r\n]+$/, "").split(/\r\n|\r|\n/).length;
  return `Pasted ${lines} lines (${bytes} bytes), hidden.`;
}

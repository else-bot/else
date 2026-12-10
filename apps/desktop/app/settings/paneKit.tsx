// What the server-reading Settings panes share: their heading, a meter
// bar, a figure with its label, a line in a tone, and the empty state.
import { effect, signal, Text, untracked, View } from "nsh";
import { Field } from "../ui/Field";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";

/** Text classes for a tone the panes' Rust names. */
export const TONE_TEXT: Record<string, string> = {
  muted: "text-muted-foreground",
  foreground: "text-foreground",
  success: "text-success",
  info: "text-primary",
  warning: "text-warning",
  danger: "text-destructive",
};

/** Background classes for a tone. */
export const TONE_BG: Record<string, string> = {
  muted: "bg-muted-foreground",
  foreground: "bg-foreground/70",
  success: "bg-success",
  info: "bg-primary",
  warning: "bg-warning",
  danger: "bg-destructive",
};

export function PaneHeading(props: { title: string; detail: string; action?: unknown }) {
  return (
    <View class="flex-row items-start gap-3">
      <View class="min-w-0 flex-1 gap-2">
        <Text role="header" class="text-xl leading-7 font-semibold text-foreground">
          {props.title}
        </Text>
        <Text class="max-w-[480px] text-sm text-muted-foreground">{props.detail}</Text>
      </View>
      {props.action as never}
    </View>
  );
}

/** A thin bar filled to `percent` (0-100) in `tone`. */
export function Bar(props: { percent: number; tone: string; height?: string }) {
  return (
    <View class={`w-full flex-row overflow-hidden rounded-sm bg-muted-foreground/10 ${props.height ?? "h-[5px]"}`}>
      <View
        class={`h-full ${TONE_BG[props.tone] ?? "bg-muted-foreground"}`}
        style={{ width: `${Math.max(0, Math.min(100, props.percent))}%` }}
      />
    </View>
  );
}

/** A figure: its label, the value, and the line under it. */
export function Figure(props: { label: string; value: string; detail: string }) {
  return (
    <View class="min-w-0 flex-1 gap-1 rounded-(--radius-lg) border border-border bg-card p-3">
      <Text class="text-xs text-muted-foreground">{props.label}</Text>
      <Text class="text-[15px] font-semibold text-foreground">{props.value}</Text>
      <Text class="text-xs leading-4 text-muted-foreground">{props.detail}</Text>
    </View>
  );
}

/** A line in a tone, on a faint wash of it. */
export function Notice(props: { text: string; tone: string }) {
  return (
    <View class="rounded-(--radius) bg-secondary p-2.5">
      <Text class={`text-xs leading-[18px] ${TONE_TEXT[props.tone] ?? "text-muted-foreground"}`}>{props.text}</Text>
    </View>
  );
}

/** Why a read failed, with Retry. */
export function Refresh(props: { text: string; onRetry: () => void }) {
  return (
    <View class="flex-row items-center gap-3">
      <Text class="flex-1 text-xs text-destructive">{props.text}</Text>
      <Button label="Retry" size="sm" onPress={props.onRetry} />
    </View>
  );
}

export function Empty(props: { icon: IconName; title: string; detail: string }) {
  return (
    <View class="items-center gap-2 py-12">
      <Icon name={props.icon} tone="muted" size="lg" />
      <Text class="text-sm font-medium text-foreground">{props.title}</Text>
      <Text class="text-center text-xs text-muted-foreground">{props.detail}</Text>
    </View>
  );
}

/** A request's problem: an unknown outcome in warning, a refusal in red. */
export function RequestProblem(props: { problem: string | null | undefined; unconfirmed: boolean }) {
  return (
    <If when={props.problem}>
      {(text) => <Text class={`text-xs leading-[18px] ${props.unconfirmed ? "text-warning" : "text-destructive"}`}>{text()}</Text>}
    </If>
  );
}

/** A field whose value Rust owns: what is typed shows at once and goes to
 * Rust, and Rust's value comes back only when it is not an echo of what
 * was typed (a reload or a revert), so fast typing never loses keys. */
export function DraftField(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  help?: string | null;
  testID?: string;
}) {
  const text = signal(untracked(() => props.value));
  let pending: string[] = [];
  effect(() => {
    const value = props.value;
    const echo = pending.indexOf(value);
    if (echo >= 0) {
      pending = pending.slice(echo + 1);
      return;
    }
    pending = [];
    if (value !== untracked(text)) text.set(value);
  });
  return (
    <Field
      label={props.label}
      placeholder={props.placeholder}
      help={props.help}
      testID={props.testID}
      value={text()}
      onChange={(value) => {
        text.set(value);
        pending.push(value);
        props.onChange(value);
      }}
    />
  );
}

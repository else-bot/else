// A labelled text field: the label above, the input, then its help or its
// error. The label is also the input's name for screen readers. A masked
// field shows an eye that reveals what it holds, as GPUI's `mask_toggle`.
// Focus draws no ring: the caret shows where typing goes.
import type { InputRef } from "nsh";
import { signal, Text, untracked, View } from "nsh";
import { Input } from "nsh/base";
import { IconButton } from "./Button";

// How many fields have the keyboard focus (one at most; counted so a blur
// and a focus in either order settle the same).
const focused = signal(0);

/** One of the app's fields has the keyboard focus. */
export const fieldFocused = () => focused() > 0;

export function Field(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  onSubmit?: () => void;
  placeholder?: string;
  help?: string | null;
  error?: string | null;
  masked?: boolean;
  multiline?: boolean;
  autoFocus?: boolean;
  /** Shows the value but takes no typing. */
  readonly?: boolean;
  mono?: boolean;
  /** No label above it: a row beside it names it (the label stays its
   * name for screen readers). */
  bare?: boolean;
  testID?: string;
  ref?: (input: InputRef) => void;
}) {
  const message = () => props.error ?? props.help ?? null;
  const shown = signal(false);
  return (
    <View class="gap-1.5">
      <If when={!props.bare}>
        <Text class="text-xs font-medium text-muted-foreground">{props.label}</Text>
      </If>
      <View class="relative">
        <Input
          ref={props.ref}
          testID={props.testID}
          value={props.value}
          onChange={({ value }) => props.onChange(value)}
          onSubmit={() => props.onSubmit?.()}
          placeholder={props.placeholder}
          masked={props.masked && !shown()}
          multiline={props.multiline}
          autoFocus={props.autoFocus}
          onFocus={() => focused.set(untracked(focused) + 1)}
          onBlur={() => focused.set(Math.max(0, untracked(focused) - 1))}
          readonly={props.readonly}
          autoCapitalize="none"
          autoCorrect={false}
          accessibilityLabel={props.label}
          accessibilityState={{ invalid: !!props.error }}
          class={`rounded-(--radius) border bg-background px-2.5 text-[13px] text-foreground ${
            props.multiline ? "min-h-24 py-2" : "h-8"
          } ${props.masked ? "pr-8" : ""} ${props.mono ? "font-mono" : ""} ${props.error ? "border-destructive" : "border-input"}`}
        />
        <If when={props.masked}>
          <View class="absolute inset-y-0 right-1 justify-center">
            <IconButton
              icon={shown() ? "eye-off" : "eye"}
              label={shown() ? `Hide ${props.label.toLowerCase()}` : `Show ${props.label.toLowerCase()}`}
              size="sm"
              onPress={() => shown.update((now) => !now)}
            />
          </View>
        </If>
      </View>
      <If when={message()}>
        {(text) => (
          <Text class={`text-xs leading-4 ${props.error ? "text-destructive" : "text-muted-foreground"}`}>{text()}</Text>
        )}
      </If>
    </View>
  );
}

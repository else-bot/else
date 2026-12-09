// A labelled text field: the label above, the input, then its help or its
// error. The label is also the input's name for screen readers.
import type { InputRef } from "nsh";
import { Text, View } from "nsh";
import { Input } from "nsh/base";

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
  testID?: string;
  ref?: (input: InputRef) => void;
}) {
  const message = () => props.error ?? props.help ?? null;
  return (
    <View class="gap-1.5">
      <Text class="text-xs font-medium text-muted-foreground">{props.label}</Text>
      <Input
        ref={props.ref}
        testID={props.testID}
        value={props.value}
        onChange={({ value }) => props.onChange(value)}
        onSubmit={() => props.onSubmit?.()}
        placeholder={props.placeholder}
        masked={props.masked}
        multiline={props.multiline}
        autoFocus={props.autoFocus}
        readonly={props.readonly}
        autoCapitalize="none"
        autoCorrect={false}
        accessibilityLabel={props.label}
        accessibilityState={{ invalid: !!props.error }}
        class={`rounded-(--radius) border bg-background px-2.5 text-[13px] text-foreground ${
          props.multiline ? "min-h-24 py-2" : "h-8"
        } ${props.mono ? "font-mono" : ""} ${props.error ? "border-destructive" : "border-input focus:border-ring"}`}
      />
      <If when={message()}>
        {(text) => (
          <Text class={`text-xs leading-4 ${props.error ? "text-destructive" : "text-muted-foreground"}`}>{text()}</Text>
        )}
      </If>
    </View>
  );
}

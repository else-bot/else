// Inset-grouped lists as iOS Settings draws them, as the Rust screens'
// `list` and `parts` do: cards of rows with a separator inset to the text,
// a section's title above and its footnote below.
import { Image, type JSX, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";
import { Haptics } from "nsh/mobile";
import checkmark from "../../assets/checkmark.svg";
import chevronRight from "../../assets/chevron-right.svg";

/** A section's card. */
export function Group(props: { class?: string; children?: JSX.Element }) {
  return <View class={`mx-4 overflow-hidden rounded-[10px] bg-card ${props.class ?? ""}`}>{props.children}</View>;
}

/** Rows in a card, a separator between each two. */
export function Card(props: { rows: JSX.Element[] }) {
  return (
    <Group>
      {props.rows.flatMap((row, i) => (i > 0 ? [<View class="ml-4 h-[0.5px] bg-border" />, row] : [row]))}
    </Group>
  );
}

/** A card with its title above and its footnote below. */
export function Section(props: { title?: string | null; rows: JSX.Element[]; footer?: string | null }) {
  return (
    <View>
      <If when={props.title}>
        {(title) => <Text class="mx-4 px-4 pb-[6px] text-[13px] text-muted-foreground">{title().toUpperCase()}</Text>}
      </If>
      <Card rows={props.rows} />
      <If when={props.footer}>{(footer) => <Footnote text={footer()} />}</If>
    </View>
  );
}

/** A section's footnote under its card. */
export function Footnote(props: { text?: string; children?: string }) {
  return (
    <Text class="mx-4 px-4 pt-[6px] text-[13px] leading-[18px] text-muted-foreground">
      {props.text ?? props.children ?? ""}
    </Text>
  );
}

/** A row that opens another screen: its title, its value, and a chevron
 * when there is something to open. */
export function LinkRow(props: { title: string; value: string; onPress?: (() => void) | null }) {
  return (
    <Button
      disabled={!props.onPress}
      onPress={() => props.onPress?.()}
      accessibilityLabel={`${props.title}, ${props.value}`}
      class="min-h-11 flex-row items-center gap-3 px-4 py-[11px] active:bg-muted"
    >
      <Text class="line-clamp-1 text-[17px] text-foreground">{props.title}</Text>
      <Text class="line-clamp-1 flex-1 text-right text-[17px] text-muted-foreground">{props.value}</Text>
      <If when={props.onPress}>
        <Image src={chevronRight} class="size-[13px] opacity-60" style={{ tintColor: token("muted-foreground") }} />
      </If>
    </Button>
  );
}

/** One option of a list that picks one, a checkmark on the picked one. */
export function OptionRow(props: {
  label: string;
  detail?: string | null;
  picked: boolean;
  enabled?: boolean;
  onPress: () => void;
}) {
  const enabled = () => props.enabled ?? true;
  return (
    <Button
      disabled={!enabled()}
      selected={props.picked}
      onPress={() => {
        Haptics.selection();
        props.onPress();
      }}
      accessibilityLabel={props.label}
      class="min-h-11 flex-row items-center px-4 py-[11px] active:bg-muted"
    >
      <View class="flex-1 gap-[2px]">
        <Text class={`text-[17px] ${enabled() ? "text-foreground" : "text-muted-foreground"}`}>{props.label}</Text>
        <If when={props.detail}>
          {(detail) => <Text class="text-[13px] leading-[18px] text-muted-foreground">{detail()}</Text>}
        </If>
      </View>
      <If when={props.picked}>
        <Image
          src={checkmark}
          accessibilityLabel="Selected"
          class="size-4"
          style={{ tintColor: token("primary") }}
        />
      </If>
    </Button>
  );
}

/** A row that acts at once, in red when it cannot be undone. */
export function ActionRow(props: { title: string; destructive?: boolean; enabled?: boolean; onPress: () => void }) {
  return (
    <Button
      disabled={!(props.enabled ?? true)}
      onPress={props.onPress}
      accessibilityLabel={props.title}
      class="min-h-11 justify-center px-4 py-[11px] active:bg-muted disabled:opacity-45"
    >
      <Text class={`text-[17px] ${props.destructive ? "text-destructive" : "text-primary"}`}>{props.title}</Text>
    </Button>
  );
}

/** A form's name field, alone in its card. */
export function NameField(props: {
  value: string;
  onChange: (value: string) => void;
  onSubmit: () => void;
  autoFocus?: boolean;
}) {
  return (
    <Group>
      <Input
        value={props.value}
        onChange={({ value }) => props.onChange(value)}
        onSubmit={props.onSubmit}
        placeholder="Name"
        accessibilityLabel="Name"
        autoFocus={props.autoFocus}
        autoCapitalize="words"
        returnKeyType="done"
        class="min-h-11 px-4 text-[17px] text-foreground"
      />
    </Group>
  );
}

/** A request's problem, in red under what it concerns. */
export function Problem(props: { text: string }) {
  return <Text class="mx-4 text-[13px] leading-[18px] text-destructive">{props.text}</Text>;
}

export function ValueRow(props: { title: string; value: string }) {
  return (
    <View
      role="button"
      accessibilityState={{ disabled: true }}
      accessibilityLabel={`${props.title}, ${props.value}`}
      class="min-h-11 flex-row items-center gap-3 px-4 py-[11px]"
    >
      <Text class="line-clamp-1 text-[17px] text-foreground">{props.title}</Text>
      <Text class="line-clamp-1 flex-1 text-right text-[17px] text-muted-foreground">{props.value}</Text>
    </View>
  );
}

// Inset grouped lists, as iOS Settings draws them (`src/ui/list.rs`): a
// section's title, its rows in a rounded card with separators between
// them, and a footnote. Rows use NSH's own disabled and selected states, so
// presses stop and screen readers say so without the app tracking it.
import { Image, type JSX, Text, token, View } from "nsh";
import { Button } from "nsh/base";
import { Switch } from "nsh-system-controls";
import { Haptics } from "nsh/mobile";
import checkmark from "../../assets/checkmark.svg";
import chevronRight from "../../assets/chevron-right.svg";

/** A section: an optional title, its rows in a card, and an optional footnote. */
export function Section(props: { title?: string; footer?: string | null; children: JSX.Element }) {
  return (
    <View>
      <If when={props.title}>
        {(title) => <Text class="mx-4 px-4 pb-1.5 text-[13px] text-muted-foreground">{title().toUpperCase()}</Text>}
      </If>
      <Card>{props.children}</Card>
      <If when={props.footer}>{(footer) => <Footnote>{footer()}</Footnote>}</If>
    </View>
  );
}

/** Rows in a rounded card; put a `<Separator />` between each two. */
export function Card(props: { children: JSX.Element }) {
  return <View class="mx-4 overflow-hidden rounded-[10px] bg-card">{props.children}</View>;
}

/** The line between two rows of a card, inset to the text as iOS does. */
export function Separator() {
  return <View class="ml-4 h-[0.5px] bg-border" />;
}

/** `rows` with a separator between each two. */
export function separated(rows: JSX.Element[]): JSX.Element[] {
  return rows.flatMap((row, i) => (i === 0 ? [row] : [<Separator />, row]));
}

/** A section's footnote under its card. */
export function Footnote(props: { children: string }) {
  return <Text class="mx-4 px-4 pt-1.5 text-[13px] leading-[18px] text-muted-foreground">{props.children}</Text>;
}

/** The disclosure chevron at the end of a row that opens another screen. */
export function Chevron() {
  return <Image src={chevronRight} class="size-[13px] opacity-60" style={{ tintColor: token("muted-foreground") }} />;
}

/** A row that opens another screen: its title, its value, and a chevron
 * when there is something to open. */
export function LinkRow(props: { title: string; value: string; onPress?: (() => void) | null }) {
  return (
    <Button
      onPress={() => props.onPress?.()}
      disabled={!props.onPress}
      accessibilityLabel={`${props.title}, ${props.value}`}
      class="min-h-11 flex-row items-center gap-3 px-4 py-[11px] active:bg-muted"
    >
      <Text class="line-clamp-1 text-[17px] text-foreground">{props.title}</Text>
      <Text class="line-clamp-1 flex-1 text-right text-[17px] text-muted-foreground">{props.value}</Text>
      <If when={props.onPress}>
        <Chevron />
      </If>
    </Button>
  );
}

/** One option of a pick-one list: its label, a detail line when it has
 * one, and a checkmark when picked. A row that cannot be picked is dimmed. */
export function OptionRow(props: {
  label: string;
  detail?: string | null;
  picked: boolean;
  enabled: boolean;
  onPress: () => void;
}) {
  return (
    <Button
      onPress={() => {
        Haptics.selection();
        props.onPress();
      }}
      disabled={!props.enabled}
      selected={props.picked}
      accessibilityLabel={props.label}
      class="min-h-11 flex-row items-center px-4 py-[11px] active:bg-muted"
    >
      <View class="flex-1 gap-0.5">
        <Text class={`text-[17px] ${props.enabled ? "text-foreground" : "text-muted-foreground"}`}>{props.label}</Text>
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

/** A setting turned on or off with the system's switch. The app owns the
 * value: a flip asks for one, and `checked` shows what the server kept. */
export function SwitchRow(props: {
  title: string;
  checked: boolean;
  enabled: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <View class="min-h-11 flex-row items-center gap-3 px-4 py-[7px]">
      <Text class="flex-1 text-[17px] text-foreground">{props.title}</Text>
      <Switch
        checked={props.checked}
        disabled={!props.enabled}
        accessibilityLabel={props.title}
        onChange={({ checked }) => props.onChange(checked)}
      />
    </View>
  );
}

/** A row that acts at once, in red when it cannot be undone. */
export function ActionRow(props: {
  title: string;
  destructive?: boolean;
  enabled: boolean;
  onPress: () => void;
}) {
  return (
    <Button
      onPress={props.onPress}
      disabled={!props.enabled}
      accessibilityLabel={props.title}
      class="min-h-11 justify-center px-4 py-[11px] active:bg-muted disabled:opacity-45"
    >
      <Text class={`text-[17px] ${props.destructive ? "text-destructive" : "text-primary"}`}>{props.title}</Text>
    </Button>
  );
}

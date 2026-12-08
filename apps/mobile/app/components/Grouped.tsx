// Grouped lists as iOS Settings lays them out: rounded cards of rows with a
// title above and a footnote under, on the grouped background.
import { Text, View, type JSX } from "nsh";

/** A card of rows, inset from the screen's edges. */
export function Group(props: { class?: string; children: JSX.Element }) {
  return <View class={`mx-4 overflow-hidden rounded-[10px] bg-card ${props.class ?? ""}`}>{props.children}</View>;
}

/** A section's footnote under its card. */
export function Footnote(props: { children: string }) {
  return <Text class="mx-4 px-4 pt-1.5 text-[13px] leading-[18px] text-muted-foreground">{props.children}</Text>;
}

/** Rows in a card under `title`, a separator between each two inset to the
 * text, and `footer` under it. */
export function Section(props: { title?: string | null; footer?: string | null; rows: JSX.Element[] }) {
  return (
    <View>
      <If when={props.title}>
        {(title) => <Text class="mx-4 px-4 pb-1.5 text-[13px] text-muted-foreground">{title().toUpperCase()}</Text>}
      </If>
      <Group>
        {props.rows.map((row, index) => (
          <View>
            {index > 0 ? <View class="ml-4 h-[0.5px] bg-border" /> : null}
            {row}
          </View>
        ))}
      </Group>
      <If when={props.footer}>{(footer) => <Footnote>{footer()}</Footnote>}</If>
    </View>
  );
}

/** A row with its title and value, as a header of an email. */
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

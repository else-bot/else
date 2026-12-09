// The rows the details panel lays out: groups of rows on a raised card, a
// row that opens something, an option to pick, an action.
import { type JSX, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { Note, SectionLabel } from "../ui/Text";

/** A titled group of rows, with a note under it. */
export function Group(props: { title?: string | null; note?: string | null; children: JSX.Element }) {
  return (
    <View class="gap-1.5">
      <If when={props.title}>{(title) => <SectionLabel text={title()} />}</If>
      <View class="overflow-hidden rounded-(--radius-lg) border border-border bg-card">{props.children}</View>
      <If when={props.note}>{(note) => <Note text={note()} />}</If>
    </View>
  );
}

/** A hairline between two rows. */
export function Divider() {
  return <View class="h-px bg-border" />;
}

/** `rows` with a divider between each two. */
export function divided(rows: JSX.Element[]): JSX.Element[] {
  return rows.flatMap((row, i) => (i === 0 ? [row] : [<Divider />, row]));
}

/** A title and its value; a press opens it when it can. */
export function LinkRow(props: { title: string; value: string; onPress?: (() => void) | null }) {
  return (
    <BaseButton
      onPress={() => props.onPress?.()}
      disabled={!props.onPress}
      accessibilityLabel={`${props.title}, ${props.value}`}
      class={`min-h-9 flex-row items-center gap-2 px-3 py-2 ${props.onPress ? "cursor-pointer hover:bg-hover" : ""}`}
    >
      <Text class="text-[13px] text-foreground">{props.title}</Text>
      <Text class="line-clamp-1 flex-1 text-right text-[13px] text-muted-foreground">{props.value}</Text>
      <If when={props.onPress}>
        <Icon name="chevron-right" tone="faint" size="xs" />
      </If>
    </BaseButton>
  );
}

/** One option of a pick-one list, checked when picked. */
export function OptionRow(props: {
  label: string;
  detail?: string | null;
  picked: boolean;
  enabled?: boolean;
  /** Listed since the owner last opened a model picker. */
  fresh?: boolean;
  /** For a provider the server cannot run: asks it to check the CLI again. */
  onRecheck?: () => Promise<void>;
  onPress: () => void;
}) {
  const checking = signal(false);
  const recheck = props.onRecheck;
  const row = (
    <BaseButton
      onPress={props.onPress}
      disabled={props.enabled === false}
      accessibilityLabel={props.label}
      accessibilityState={{ selected: props.picked }}
      class={`min-h-9 flex-row items-center gap-2 px-3 py-2 disabled:opacity-45 ${
        props.enabled === false ? "" : "cursor-pointer hover:bg-hover"
      }`}
    >
      <View class="flex-1 gap-0.5">
        <View class="flex-row items-center gap-1.5">
          <Text class="text-[13px] text-foreground">{props.label}</Text>
          <If when={props.fresh}>
            <View class="rounded-full bg-primary px-1.5 py-px">
              <Text class="text-[10px] font-semibold text-primary-foreground">New</Text>
            </View>
          </If>
        </View>
        <If when={props.detail}>{(detail) => <Text class="text-xs text-muted-foreground">{detail()}</Text>}</If>
      </View>
      <If when={props.picked}>
        <Icon name="check" tone="primary" label="Selected" />
      </If>
    </BaseButton>
  );
  if (!recheck || props.enabled !== false) return row;
  return (
    <View class="flex-row items-center pr-3">
      <View class="flex-1">{row}</View>
      <Button
        label={checking() ? "Checking…" : "Check again"}
        size="sm"
        disabled={checking()}
        onPress={() => {
          checking.set(true);
          recheck()
            .catch(() => {})
            .finally(() => checking.set(false));
        }}
      />
    </View>
  );
}

/** An action in a row: red when it cannot be undone. */
export function ActionRow(props: { title: string; destructive?: boolean; enabled?: boolean; onPress: () => void }) {
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={props.enabled === false}
      class={`min-h-9 justify-center px-3 py-2 disabled:opacity-45 ${
        props.enabled === false ? "" : "cursor-pointer hover:bg-hover"
      }`}
    >
      <Text class={`text-[13px] ${props.destructive ? "text-destructive" : "text-primary"}`}>{props.title}</Text>
    </BaseButton>
  );
}

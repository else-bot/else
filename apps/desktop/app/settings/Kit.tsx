// What the Settings panes share, as the GPUI app draws them: a page's
// heading, the empty state of an inventory, its search field, grouped
// lists of rows, chips, and the lines under an action.
import type { JSX } from "nsh";
import { Text, View } from "nsh";
import { Input } from "nsh/base";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { Note, Problem } from "../ui/Text";

/** A page's title, what it is for, and its actions at the trailing edge. */
export function PageHeading(props: { title: string; description: string; actions?: JSX.Element }) {
  return (
    <View class="flex-row items-start gap-3">
      <View class="flex-1 gap-2">
        <Text role="header" class="text-xl leading-7 font-semibold text-foreground">
          {props.title}
        </Text>
        <Text class="max-w-[480px] text-sm text-muted-foreground">{props.description}</Text>
      </View>
      <If when={props.actions}>{(actions) => <View class="flex-row gap-2">{actions()}</View>}</If>
    </View>
  );
}

/** An inventory with nothing in it: an icon, a title, one line, and the
 * button that fixes it, a little above the middle. */
export function EmptyState(props: {
  icon: IconName;
  title: string;
  detail: string;
  action: string;
  onAction: () => void;
}) {
  return (
    <View class="flex-1 items-center justify-center pb-10 pt-16">
      <View class="size-7 items-center justify-center">
        <Icon name={props.icon} tone="faint" size="lg" />
      </View>
      <Text class="pt-3 text-[15px] font-semibold text-foreground">{props.title}</Text>
      <Text class="pt-1 text-[13px] text-muted-foreground">{props.detail}</Text>
      <View class="pt-4">
        <Button label={props.action} icon="message-square" onPress={props.onAction} />
      </View>
    </View>
  );
}

/** A search field with its icon, at most 340 points wide. */
export function SearchField(props: { label: string; value: string; onChange: (value: string) => void }) {
  return (
    <View class="h-7 max-w-[340px] flex-row items-center gap-1.5 rounded-(--radius) border border-input bg-background px-2">
      <Icon name="search" tone="muted" size="xs" />
      <Input
        value={props.value}
        onChange={({ value }) => props.onChange(value)}
        placeholder={props.label}
        accessibilityLabel={props.label}
        autoCapitalize="none"
        autoCorrect={false}
        class="flex-1 text-[13px] text-foreground"
      />
    </View>
  );
}

/** Rows in one rounded, bordered group, a line between each. */
export function GroupedList(props: { children: JSX.Element[] }) {
  return (
    <View class="overflow-hidden rounded-(--radius-lg) border border-border">
      {props.children.map((child, at) => (
        <View class={at === 0 ? "" : "border-t border-border"}>{child}</View>
      ))}
    </View>
  );
}

/** One row of a grouped list: an icon in a tile, a title over a detail,
 * and what it does at the trailing edge. */
export function ListRow(props: {
  icon?: IconName;
  image?: JSX.Element;
  title: string;
  detail: string;
  trailing?: JSX.Element;
}) {
  return (
    <View class="flex-row items-center gap-3 px-4 py-3">
      <View class="size-8 items-center justify-center rounded-(--radius) bg-secondary">
        {props.image ?? (props.icon ? <Icon name={props.icon} tone="foreground" size="md" /> : null)}
      </View>
      <View class="flex-1 gap-0.5">
        <Text class="text-[13px] font-medium text-foreground">{props.title}</Text>
        <Text class="text-xs text-muted-foreground">{props.detail}</Text>
      </View>
      <If when={props.trailing}>{(trailing) => <View class="flex-row items-center gap-1">{trailing()}</View>}</If>
    </View>
  );
}

export type ChipTone = "primary" | "success" | "warning";

const CHIP_SURFACES: Record<ChipTone, string> = {
  primary: "bg-primary/12",
  success: "bg-success/12",
  warning: "bg-warning/12",
};

const CHIP_LABELS: Record<ChipTone, string> = {
  primary: "text-primary",
  success: "text-success",
  warning: "text-warning",
};

/** A short tinted label: who a skill serves, whether its key is set. */
export function Chip(props: { text: string; tone: ChipTone }) {
  return (
    <View class={`rounded-(--radius) px-2 py-1 ${CHIP_SURFACES[props.tone]}`}>
      <Text class={`text-xs ${CHIP_LABELS[props.tone]}`}>{props.text}</Text>
    </View>
  );
}

/** What the last action did and why it failed, under the page. */
export function Outcome(props: { notice?: string | null; problem?: string | null }) {
  return (
    <>
      <If when={props.problem}>{(text) => <Problem text={text()} />}</If>
      <If when={props.notice}>{(text) => <Text class="text-[13px] text-muted-foreground">{text()}</Text>}</If>
    </>
  );
}

/** The heading over a list: its count, and what its trailing column says. */
export function ListHeader(props: { count: string; column: string }) {
  return (
    <View class="flex-row justify-between border-b border-border pb-2">
      <Text class="text-xs text-muted-foreground">{props.count}</Text>
      <Text class="pr-[50px] text-xs text-muted-foreground">{props.column}</Text>
    </View>
  );
}

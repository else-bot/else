// A settled draft folded to one line, as the GPUI card draws it: what it
// is, what became of it and to whom; a press shows what it said. A standing
// "Approve always" shows with Stop approving always, and a failed or
// uncertain one says what to do.
import { signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Cards, type DraftReceiptItem } from "else-native";
import { Button } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Icon, type IconTone } from "../ui/Icon";
import { Note } from "./CardParts";

const TONES: Record<string, IconTone> = { success: "success", danger: "destructive", warning: "warning" };

export function DraftReceipt(props: { bot: string; receipt: DraftReceiptItem }) {
  const receipt = () => props.receipt;
  const expanded = signal(false);
  const stopping = signal(false);
  const stop = () => {
    stopping.set(true);
    Cards.stopApprovingAlways(props.bot, receipt().id)
      .catch(alertProblem("Couldn't stop approving always"))
      .finally(() => stopping.set(false));
  };
  return (
    <View class="my-2 overflow-hidden rounded-(--radius-lg) bg-secondary">
      <BaseButton
        onPress={() => expanded.set(!expanded())}
        accessibilityLabel={`${receipt().title} ${receipt().status} ${receipt().audience}`}
        accessibilityState={{ expanded: expanded() }}
        class="cursor-pointer flex-row items-center gap-2 p-3 hover:bg-hover"
      >
        <Icon
          name={receipt().sent ? "check" : receipt().email ? "mail" : "message-square"}
          tone={TONES[receipt().tone] ?? "muted"}
          size="md"
        />
        <Text class="text-sm font-medium text-foreground">{receipt().title}</Text>
        <Text class="text-xs text-muted-foreground">{receipt().status}</Text>
        <Text class="flex-1 truncate text-xs text-muted-foreground">{receipt().audience}</Text>
        <Icon name={expanded() ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
      </BaseButton>
      <If when={receipt().files.length > 0}>
        <View class="px-4 pb-3">
          <Note text={`Attached: ${receipt().files.join(", ")}`} />
        </View>
      </If>
      <If when={expanded() && receipt().readable}>
        <View class="gap-3 border-t border-border p-4">
          <If when={receipt().subject}>
            {(subject) => <Text class="text-sm font-semibold text-foreground">{subject()}</Text>}
          </If>
          {receipt().fields.map((field) => (
            <View class="flex-row items-start">
              <Text class="w-20 text-[13px] leading-5 text-muted-foreground">{field.label}</Text>
              <Text class="flex-1 text-[13px] leading-5 text-foreground">{field.value}</Text>
            </View>
          ))}
          <Text class="select-text text-sm text-foreground">{receipt().body}</Text>
        </View>
      </If>
      <If when={receipt().approvesAlways}>
        {(always) => (
          <View class="flex-row items-center gap-2 px-4 pb-3">
            <View class="flex-1">
              <Note text={always()} />
            </View>
            <Button label="Stop approving always" size="sm" variant="ghost" disabled={stopping()} onPress={stop} />
          </View>
        )}
      </If>
      <If when={receipt().detail || receipt().advice}>
        <View class="gap-1 px-4 pb-3">
          <If when={receipt().detail}>{(detail) => <Note text={detail()} />}</If>
          <If when={receipt().advice}>{(advice) => <Note text={advice()} />}</If>
        </View>
      </If>
    </View>
  );
}

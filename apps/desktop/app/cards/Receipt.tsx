// A settled question folded to one line, as the GPUI card draws it: a check
// when it was answered, the title and what happened, and a press shows its
// context. A choice's receipt has a divider above saying how the bot went on.
import { signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import type { ReceiptItem } from "else-native";
import { Icon } from "../ui/Icon";
import { CardContext } from "./CardParts";

export function Receipt(props: { receipt: ReceiptItem }) {
  const receipt = () => props.receipt;
  const expanded = signal(false);
  return (
    <View class="my-2 gap-2">
      <If when={receipt().marker}>
        {(marker) => (
          <View class="flex-row items-center gap-2.5">
            <View class={`h-px flex-1 ${receipt().done ? "bg-success/35" : "bg-muted-foreground/35"}`} />
            <Text class={`text-xs font-medium ${receipt().done ? "text-success" : "text-muted-foreground"}`}>
              {marker()}
            </Text>
            <View class={`h-px flex-1 ${receipt().done ? "bg-success/35" : "bg-muted-foreground/35"}`} />
          </View>
        )}
      </If>
      <View class="rounded-(--radius-lg) bg-secondary">
        <BaseButton
          onPress={() => expanded.set(!expanded())}
          accessibilityLabel={`${receipt().title} ${receipt().outcome}`}
          accessibilityState={{ expanded: expanded() }}
          class="cursor-pointer flex-row items-center gap-3 rounded-(--radius-lg) px-4 py-3 hover:bg-hover"
        >
          <Icon name={receipt().done ? "check" : "circle-off"} tone={receipt().done ? "success" : "muted"} size="md" />
          <View class="flex-1 gap-0.5">
            <Text class={`text-sm font-medium ${receipt().done ? "text-foreground" : "text-muted-foreground"}`}>
              {receipt().title}
            </Text>
            <Text class="text-xs text-muted-foreground">{receipt().outcome}</Text>
          </View>
          <Icon name={expanded() ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
        </BaseButton>
        <If when={expanded() ? receipt().context : null}>
          {(context) => (
            <View class="px-4 pb-4">
              <CardContext context={context()!} muted />
            </View>
          )}
        </If>
      </View>
    </View>
  );
}

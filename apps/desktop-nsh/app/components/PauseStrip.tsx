// The strip above the composer while the server pauses work for a backup
// or an update, with the minutes a backup has left; messages sent
// meanwhile go when it ends. The words and the countdown are Rust's.
import { Text, View } from "nsh";
import { ServerPauses } from "else-native";
import { follow } from "else-native/session";
import { Icon } from "../ui/Icon";

const strip = follow<string | null>(ServerPauses.strip(), null);

export function PauseStrip() {
  return (
    <If when={strip()}>
      {(text) => (
        <View accessibilityLiveRegion="polite" class="flex-row items-center justify-center gap-2 border-t border-border bg-card px-5 py-1.5">
          <Icon name="hourglass" tone="muted" size="xs" />
          <Text class="text-xs text-muted-foreground">{text()}</Text>
        </View>
      )}
    </If>
  );
}

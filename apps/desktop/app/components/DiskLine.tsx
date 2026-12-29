// The line above the composer while the server's disk is near or below the
// space it keeps in reserve. The words are Rust's (`ServerDisks`).
import { Text, View } from "nsh";
import { ServerDisks } from "else-native";
import { Icon } from "../ui/Icon";

const line = await ServerDisks.line();

export function DiskLine() {
  return (
    <If when={line()}>
      {(disk) => (
        <View accessibilityLiveRegion="polite" class="flex-row items-start justify-center gap-2 border-t border-border bg-card px-5 py-1.5">
          <View class="h-[18px] justify-center">
            <Icon name="triangle-alert" tone={disk().full ? "destructive" : "warning"} size="xs" />
          </View>
          <Text class={`shrink text-xs leading-[18px] ${disk().full ? "text-destructive" : "text-warning"}`}>{disk().text}</Text>
        </View>
      )}
    </If>
  );
}

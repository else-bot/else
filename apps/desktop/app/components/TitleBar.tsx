// The app's own title bar on macOS, under the window's traffic lights: a
// strip in the sidebar's color that moves the window. Elsewhere the system
// draws its title bar.
import { platform, View } from "nsh";
import { isAvailable, titleBar } from "nsh/desktop";

export function TitleBar() {
  return (
    <If when={isAvailable && platform.os === "macos"}>
      <View
        desktop={{ windowDrag: true }}
        class="w-full border-b border-sidebar-border bg-sidebar"
        style={{ height: Math.max(titleBar().height, 28) }}
      />
    </If>
  );
}

// The connected server's window: the sidebar, the selected bot's
// conversation, and its details panel on the right, with the dialogs over
// them. Made again for each server, so a switch starts afresh.
import { effect, untracked, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { Session } from "else-native";
import { follow } from "else-native/session";
import { Dialogs } from "../components/Dialogs";
import { Sidebar } from "../components/Sidebar";
import { Conversation, NoConversation } from "../components/Conversation";
import { DetailsPanel } from "../panels/DetailsPanel";
import { SettingsSheet } from "../settings/SettingsSheet";
import { details, keepSelection, resetWindow, select, selected, setDetails } from "../store";

export function Shell() {
  untracked(resetWindow);
  // The first bot once the list loads; none once the selected one is gone.
  effect(keepSelection);
  // A bot deleted here or on another device: its panes close.
  const deleted = follow(Session.deletions(), { bot: null, serial: 0 });
  effect(() => {
    const bot = deleted().bot;
    if (bot && untracked(selected) === bot) {
      untracked(() => {
        select(null);
        setDetails(false);
      });
    }
  });
  return (
    <View class="flex-1">
      <ResizablePanelGroup
        class="flex-1"
        handleClass="bg-sidebar-border"
        handleAccessibilityLabel="Resize the pane"
      >
        <ResizablePanel size={240} minSize={200} maxSize={420} fixed>
          <Sidebar />
        </ResizablePanel>
        <ResizablePanel minSize={360}>
          {/* One conversation at a time: a new selection opens its own. */}
          <View class="flex-1">
            {() => {
              const bot = selected();
              return bot ? <Conversation bot={bot} /> : <NoConversation />;
            }}
          </View>
        </ResizablePanel>
        <ResizablePanel size={336} minSize={280} maxSize={520} fixed visible={details() && selected() !== null}>
          <View class="flex-1">
            {() => {
              const bot = selected();
              return bot && details() ? <DetailsPanel bot={bot} /> : null;
            }}
          </View>
        </ResizablePanel>
      </ResizablePanelGroup>
      <Dialogs />
      <SettingsSheet />
    </View>
  );
}

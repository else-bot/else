// The connected server's window: the sidebar, the selected bot's
// conversation, and its details panel on the right, with the dialogs over
// them. Made again for each server, so a switch starts afresh.
import { type Accessor, effect, signal, untracked, View } from "nsh";
import { ResizablePanel, ResizablePanelGroup } from "nsh/base";
import { Layout, type LayoutState, Servers, Session } from "else-native";
import { follow } from "else-native/session";
import { Dialogs } from "../components/Dialogs";
import { Sidebar } from "../components/Sidebar";
import { Conversation, NoConversation } from "../components/Conversation";
import { DetailsPanel } from "../panels/DetailsPanel";
import { SettingsSheet } from "../settings/SettingsSheet";
import { fitPanes } from "./panes";
import { activeServer } from "../servers";
import { details, keepSelection, resetWindow, select, selected, setDetails } from "../store";

/** Until the server's layout is read: the GPUI app's first widths. */
const FIRST_LAYOUT: LayoutState = { sidebarWidth: 240, detailsWidth: 336, lastBot: null };

export function Shell() {
  untracked(resetWindow);
  // The panes' widths and the bot to reopen, kept per server.
  const reader = signal<Accessor<LayoutState> | null>(null);
  Layout.state().then((read) => reader.set(read));
  const layout = () => reader()?.() ?? FIRST_LAYOUT;
  // Once the layout is read, the bot last opened on this server when the
  // list loads, else the first; none once the selected one is gone.
  effect(() => {
    const read = reader();
    if (read) keepSelection(read().lastBot);
  });
  effect(() => {
    const bot = selected();
    if (bot) Layout.setLastBot(bot).catch(() => {});
  });
  // The bot shown goes first among the quick switcher's recents, as the
  // GPUI app remembers it, however it was opened.
  effect(() => {
    const bot = selected();
    const server = activeServer()?.id;
    if (bot && server) Servers.remember(server, bot).catch(() => {});
  });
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
  // The shell's width once laid out: a narrow window hides the sidebar
  // while details show and caps the details panel, as GPUI did.
  const width = signal<number | null>(null);
  const panes = () =>
    fitPanes(width(), layout().sidebarWidth, layout().detailsWidth, details() && selected() !== null);
  return (
    <View class="flex-1" onLayout={(e) => width.set(e.bounds.size.width)}>
      <ResizablePanelGroup
        class="flex-1"
        handleClass="bg-sidebar-border"
        handleAccessibilityLabel="Resize the pane"
      >
        <ResizablePanel
          size={layout().sidebarWidth}
          minSize={180}
          maxSize={420}
          fixed
          visible={panes().sidebarShown}
          onResize={({ size }) => Layout.setSidebarWidth(size)}
        >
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
        <ResizablePanel
          size={panes().details}
          minSize={280}
          maxSize={560}
          fixed
          visible={details() && selected() !== null}
          onResize={({ size }) => Layout.setDetailsWidth(size)}
        >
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

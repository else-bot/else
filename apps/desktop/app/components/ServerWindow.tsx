// What the saved servers add around the connected window: the rail on the
// left, the quick switcher and the server dialogs over it, and, while it
// is mounted, the Dock badge and a notification per new reply on any
// server. A notification's click opens its bot on its server.
import { cleanup, effect, type JSX, Text, untracked, View } from "nsh";
import { Notifications } from "nsh";
import { currentWindow, isAvailable } from "nsh/desktop";
import { Servers } from "else-native";
import { Desktop, Updates } from "else-native-desktop";
import { follow } from "else-native/session";
import { closeServerDialog, landPendingBot, openBot, openServer, serverDialog, servers } from "../servers";
import { Button } from "../ui/Button";
import { selected } from "../store";
import { IconEditor } from "./IconEditor";
import { QuickSwitcher } from "./QuickSwitcher";
import { ServerRail } from "./ServerRail";
import { blurred, onKeyDown, onKeyUp } from "./serverKeys";

export function ServerWindow(props: { children: JSX.Element }) {
  Servers.start();
  // A bot the switcher or a notification opened on another server.
  effect(landPendingBot);
  // A removed server's update checks end, and an edited key's restart.
  effect(() => {
    servers();
    untracked(() => Updates.sync());
  });
  dockBadge();
  notifications();
  // Holding Primary shows the rail's Primary+1…9 hints.
  if (isAvailable) {
    const stop = currentWindow().on("focusChange", ({ focused }) => {
      if (!focused) blurred();
    });
    cleanup(stop);
  }
  return (
    <View class="flex-1 flex-row" onKeyDown={onKeyDown} onKeyUp={onKeyUp}>
      <ServerRail />
      <View class="flex-1">
        <SwitchFailure />
        <View class="flex-1">{props.children}</View>
      </View>
      <QuickSwitcher />
      <ServerDialogs />
    </View>
  );
}

/** Why the server a switch opened can't be reached, with Retry and the
 * way back, as GPUI's strip over the shown server. */
function SwitchFailure() {
  const failure = follow(Servers.switchFailure(), null);
  return (
    <If when={failure()}>
      {(now) => (
        <View class="flex-row items-center gap-2 border-b border-border px-3 py-1.5" testID="switch-failure">
          <Text class="min-w-0 flex-1 text-xs text-destructive">{now().message}</Text>
          <Button label="Retry" size="sm" onPress={() => Servers.retrySwitch()} />
          <If when={now().back}>
            {(back) => (
              <Button label={now().backLabel ?? "Switch back"} size="sm" variant="ghost" onPress={() => openServer(back())} />
            )}
          </If>
        </View>
      )}
    </If>
  );
}

function ServerDialogs() {
  return (
    <View>
      {() => {
        const dialog = serverDialog();
        if (!dialog) return null;
        return untracked(() => <IconEditor server={dialog.server} onClose={closeServerDialog} />);
      }}
    </View>
  );
}

/** Unread replies across the servers that answer, `!` while something
 * waits on the owner or a task failed (macOS only: a Linux dock shows the
 * count). */
function dockBadge() {
  const badge = follow(Servers.dockBadge(), { label: null, unread: 0 });
  effect(() => {
    const { label, unread } = badge();
    Desktop.setDockBadge(label ?? null, unread);
  });
  cleanup(() => Desktop.setDockBadge(null, 0));
}

/** Shows Rust's notifications through NSH's `Notifications` (macOS's
 * notification centre for a signed bundle, the freedesktop service on
 * Linux); the replies the owner is reading are left out. */
function notifications() {
  // What the owner is looking at: the selected bot, while the window has
  // the keyboard.
  let focused = true;
  const tell = () => Servers.setViewing(untracked(selected), focused).catch(() => {});
  effect(() => {
    selected();
    tell();
  });
  if (isAvailable) {
    const stop = currentWindow().on("focusChange", (e) => {
      focused = e.focused;
      tell();
    });
    cleanup(stop);
  }
  const open = (tag: string) => {
    const parts = Servers.parseTag(tag);
    if (parts) openBot(parts[0], parts[1]);
  };
  try {
    cleanup(Notifications.on("press", (press) => open(press.id)));
  } catch {
    // No notifications capability or platform support.
  }
  let asked = false;
  const stopAlerts = Servers.onAlert(async (event) => {
    try {
      if (event.kind === "close") {
        await Notifications.close(event.tag);
        return;
      }
      if (!asked) {
        asked = true;
        if ((await Notifications.permission()) === "default") await Notifications.requestPermission();
      }
      await Notifications.show({ id: event.tag, title: event.title, body: event.body });
    } catch {
      // Unavailable (not a signed bundle) or refused: the rail still shows it.
    }
  });
  cleanup(stopAlerts);
}

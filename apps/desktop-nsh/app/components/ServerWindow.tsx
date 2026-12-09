// What the saved servers add around the connected window: the rail on the
// left, the quick switcher and the server dialogs over it, and, while it
// is mounted, the Dock badge and a notification per new reply on any
// server. A notification's click opens its bot on its server.
import { cleanup, effect, type JSX, untracked, View } from "nsh";
import { Notifications } from "nsh";
import { currentWindow, isAvailable } from "nsh/desktop";
import { Servers } from "else-native";
import { Desktop, Updates } from "else-native-desktop";
import { follow } from "else-native/session";
import { closeServerDialog, landPendingBot, openBot, serverDialog, servers } from "../servers";
import { selected } from "../store";
import { ServerEditor } from "../settings/ServerEditor";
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
      <View class="flex-1">{props.children}</View>
      <QuickSwitcher />
      <ServerDialogs />
    </View>
  );
}

function ServerDialogs() {
  return (
    <View>
      {() => {
        const dialog = serverDialog();
        if (!dialog) return null;
        return untracked(() => {
          switch (dialog.kind) {
            case "icon":
              return <IconEditor server={dialog.server} onClose={closeServerDialog} />;
            case "edit":
              return <ServerEditor server={dialog.server} onClose={closeServerDialog} />;
            case "add":
              return <ServerEditor server={null} onClose={closeServerDialog} />;
          }
        });
      }}
    </View>
  );
}

/** Unread replies across the servers that answer, `!` while something
 * waits on the owner or a task failed. */
function dockBadge() {
  const label = follow(Servers.dockBadge(), null);
  effect(() => Desktop.setDockBadge(label()));
  cleanup(() => Desktop.setDockBadge(null));
}

/** Shows Rust's notifications: NSH's on macOS (a signed bundle), D-Bus on
 * Linux; the replies the owner is reading are left out. */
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
  // Registered now: a cleanup called in the `.then` below has no owner and
  // would be dropped, leaving a second listener after a reconnect.
  let listening = true;
  let stopPresses: (() => void) | null = null;
  cleanup(() => {
    listening = false;
    stopPresses?.();
  });
  Desktop.postsNotifications().then((own) => {
    if (!listening) return;
    if (own) {
      const next = () =>
        Desktop.nextNotificationPress().then((tag) => {
          if (!listening) return;
          if (tag) open(tag);
          next();
        });
      next();
      return;
    }
    try {
      stopPresses = Notifications.on("press", (press) => open(press.id));
    } catch {
      // No notifications capability or platform support.
    }
  });
  let asked = false;
  const stopAlerts = Servers.onAlert(async (event) => {
    if (await Desktop.postsNotifications()) {
      if (event.kind === "show") Desktop.notify(event.tag, event.title, event.body);
      else Desktop.closeNotification(event.tag);
      return;
    }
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

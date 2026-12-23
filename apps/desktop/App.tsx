// else.bot on the desktop: one window with the app's own title bar, the
// connect screen while no server is saved, else the sidebar, the
// conversation and the details panel. The server's state is Rust's
// (`else-native`); the desktop keeps its servers in the desktop registry
// the GPUI app keeps them in, so an upgrade keeps them. When the saved
// server is this computer's installed one, opening the app starts it again
// (`app/local.ts`). On macOS closing the window hides the app, as the GPUI
// app does; the Dock icon brings it back, and the window opens where the
// GPUI app's frame file says (`app/windowFrame.ts`).
import { computed, mount, platform, signal, untracked, View } from "nsh";
import { Application, isAvailable, Window } from "nsh/desktop";
import { Session } from "else-native";
import { link } from "else-native/session";
import { message } from "else-native/scope";
import { launch } from "./app/local";
import { rememberFrame, restoredFrame } from "./app/windowFrame";
import { ApplicationMenu } from "./app/menu";
import { Connect } from "./app/pages/Connect";
import { Shell } from "./app/pages/Shell";
import { Welcome } from "./app/pages/Welcome";
import { TitleBar } from "./app/components/TitleBar";
import { ServerWindow } from "./app/components/ServerWindow";
import { Desktop } from "else-native-desktop";
import { MenuHost } from "./app/ui/ContextMenu";
import { closeSettings } from "./app/settings/sheet";

/** The window's title: `ELSE_DESKTOP_TITLE`, else "else.bot". */
const windowTitle = await Desktop.windowTitle();

/** How the start went: still going, done, the saved server is this
 * computer's installed one (the connect screen starts it), or why the
 * saved servers could not be read (the connect screen says it). */
type Start =
  | { kind: "starting" }
  | { kind: "started" }
  | { kind: "local" }
  | { kind: "failed"; problem: string };

const start = signal<Start>({ kind: "starting" });

async function open(): Promise<Start> {
  // The desktop keeps its servers in the desktop registry, beside the
  // installation's or the environment's profile (the launch's, which also
  // reads a `.env` in the working directory, as the GPUI app does).
  if (platform.desktop) await Session.useRegistry(launch.profile ?? (await Session.desktopProfile()));
  if (launch.ownsSaved) return { kind: "local" };
  await Session.resume();
  return { kind: "started" };
}

open().then(
  (started) => start.set(started),
  (error) => start.set({ kind: "failed", problem: message(error) }),
);

// A new session with a server rebuilds the screens; 0 is none. The server
// rail around them stays.
const session = computed(() => link().session);
const connected = computed(() => session() !== 0);

function App() {
  return (
    <View class="flex-1 bg-background">
      <MenuHost>
        <TitleBar />
        <View class="flex-1">
          {() => {
            const now = start();
            if (now.kind === "starting") return null;
            if (connected())
              return (
                <ServerWindow>
                  {() => {
                    session();
                    return untracked(() => <Welcome>{() => <Shell />}</Welcome>);
                  }}
                </ServerWindow>
              );
            return <Connect problem={now.kind === "failed" ? now.problem : null} autoStart={now.kind === "local"} />;
          }}
        </View>
        <If when={isAvailable}>
          <ApplicationMenu />
        </If>
      </MenuHost>
    </View>
  );
}

// macOS keeps the app running with its window hidden; the Dock icon, a
// Finder reopen or a later launch shows it again.
const hides = platform.os === "macos";
if (isAvailable && hides) Application.on("reopen", () => Window.get("main")?.focus());
// Linux: Omarchy's live palette and the GPUI app's UI font, when present.
if (platform.os === "linux") Desktop.followLinuxAppearance();

mount(() => (
  <Window
    id="main"
    title={windowTitle}
    defaultSize={{ width: 1100, height: 720 }}
    minSize={{ width: 640, height: 420 }}
    // macOS reopens it where the GPUI app's frame file says, per display;
    // elsewhere NSH keeps its placement.
    restoreBounds={!hides}
    {...(hides ? restoredFrame() : {})}
    onBoundsChange={() => hides && rememberFrame("main")}
    onModeChange={() => hides && rememberFrame("main")}
    onDisplayChange={() => hides && rememberFrame("main")}
    closeOnPress={!hides}
    onClosePress={() => {
      if (!hides) return;
      // Settings closes with the window, as the GPUI app's does.
      closeSettings(true);
      Window.get("main")?.hide();
    }}
    titleBar={platform.os === "macos" ? { style: "hidden" } : undefined}
  >
    {App}
  </Window>
));

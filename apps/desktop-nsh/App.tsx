// else.bot on the desktop: one window with the app's own title bar, the
// connect screen while no server is saved, else the sidebar, the
// conversation and the details panel. The server's state is Rust's
// (`else-native`); the desktop keeps its servers in the desktop registry
// the GPUI app keeps them in, so an upgrade keeps them.
import { computed, mount, platform, signal, untracked, View } from "nsh";
import { isAvailable, Window } from "nsh/desktop";
import { Session } from "else-native";
import { link, ready } from "else-native/session";
import { message } from "else-native/scope";
import { ApplicationMenu } from "./app/menu";
import { Connect } from "./app/pages/Connect";
import { Shell } from "./app/pages/Shell";
import { TitleBar } from "./app/components/TitleBar";
import { ServerWindow } from "./app/components/ServerWindow";

/** How the start went: still going, done, or why the saved servers could
 * not be read (the connect screen says it). */
type Start = { kind: "starting" } | { kind: "started" } | { kind: "failed"; problem: string };

const start = signal<Start>({ kind: "starting" });

async function open() {
  // The desktop keeps its servers in the desktop registry, beside the
  // installation's or the environment's profile.
  if (platform.desktop) await Session.useRegistry(await Session.desktopProfile());
  await ready;
  await Session.resume();
}

open().then(
  () => start.set({ kind: "started" }),
  (error) => start.set({ kind: "failed", problem: message(error) }),
);

// A new session with a server rebuilds the screens; 0 is none. The server
// rail around them stays.
const session = computed(() => link().session);
const connected = computed(() => session() !== 0);

function App() {
  return (
    <View class="flex-1 bg-background">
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
                  return untracked(() => <Shell />);
                }}
              </ServerWindow>
            );
          return <Connect problem={now.kind === "failed" ? now.problem : null} />;
        }}
      </View>
      <If when={isAvailable}>
        <ApplicationMenu />
      </If>
    </View>
  );
}

mount(() => (
  <Window
    id="main"
    title="else.bot"
    defaultSize={{ width: 1100, height: 720 }}
    minSize={{ width: 640, height: 420 }}
    restoreBounds
    titleBar={platform.os === "macos" ? { style: "hidden" } : undefined}
  >
    {App}
  </Window>
));

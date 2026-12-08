// The app in TSX, on the shared client layer (`else-native`). It grows
// beside the shipped Rust app (`src/ui`, `nsh.json` "root") until it
// replaces it: run it with `nsh run App.tsx --target ios`.
import { computed, mount, signal, View } from "nsh";
import { createNavStack, NavStack } from "nsh/base";
import { Window } from "nsh/desktop";
import { Session } from "else-native";
import { link, ready } from "else-native/session";
import { newStack } from "./app/nav";
import { BotList } from "./app/pages/BotList";
import { Chat } from "./app/pages/Chat";
import { DetailsPage } from "./app/pages/Details";
import { Model } from "./app/pages/Model";
import { Routine } from "./app/pages/Routine";
import { Rules, RulesVersion } from "./app/pages/Rules";
import { Soon } from "./app/pages/Soon";
import { Connect } from "./app/pages/Connect";

// Nothing shows until the saved server is open, so the connect form never
// flashes before it.
const started = signal(false);
Promise.all([ready, Session.resume().catch((error) => console.warn(String(error)))]).finally(() =>
  started.set(true),
);

// Only a new session with a server rebuilds the screens (a switch, or the
// same server added again with a new key), not each change of its live
// connection. 0 is none.
const session = computed(() => link().session);

function Connected() {
  const stack = newStack();
  return (
    <NavStack state={stack} class="flex-1">
      {(route) => {
        switch (route.name) {
          case "bots":
            return <BotList />;
          case "chat":
            return <Chat bot={route.bot} title={route.title} />;
          case "details":
            return <DetailsPage bot={route.bot} />;
          case "model":
            return <Model bot={route.bot} />;
          case "rules":
            return <Rules bot={route.bot} />;
          case "rules-version":
            return <RulesVersion bot={route.bot} version={route.version} />;
          case "routine":
            return <Routine bot={route.bot} routine={route.routine} />;
          case "category-picker":
            return <Soon title="Category" />;
          case "edit-bot":
            return <Soon title="Edit Bot" />;
          case "search":
            return <Soon title="Search" />;
          case "mail":
            return <Soon title={route.subject} />;
          case "add-server":
            return <Connect first={false} />;
        }
      }}
    </NavStack>
  );
}

/** The first screen, with no server saved: the connect form in a stack of
 * its own, as a page needs one. */
function FirstServer() {
  return (
    <NavStack state={createNavStack(["connect"])} class="flex-1">
      {() => <Connect first />}
    </NavStack>
  );
}

function App() {
  return (
    <View class="flex-1 bg-background">
      {() => (!started() ? null : session() ? <Connected /> : <FirstServer />)}
    </View>
  );
}

mount(() => (
  <Window id="main" title="else.bot" defaultSize={{ width: 402, height: 874 }}>
    {App}
  </Window>
));

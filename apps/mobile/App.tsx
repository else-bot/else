// The app in TSX, on the shared client layer (`else-native`). It grows
// beside the shipped Rust app (`src/ui`, `nsh.json` "root") until it
// replaces it: run it with `nsh run App.tsx --target ios`.
import { computed, effect, mount, signal, untracked, View } from "nsh";
import { createNavStack, NavStack } from "nsh/base";
import { Window } from "nsh/desktop";
import { Session } from "else-native";
import { link, ready } from "else-native/session";
import { follow } from "./app/follow";
import { newStack } from "./app/nav";
import { BotList } from "./app/pages/BotList";
import { FormSheet } from "./app/pages/BotForm";
import { CategoryEditorPage, CategoryList, CategoryPickerPage } from "./app/pages/Categories";
import { Chat } from "./app/pages/Chat";
import { Email } from "./app/pages/Mail";
import { ChatSearch, Match } from "./app/pages/Search";
import { DetailsPage } from "./app/pages/Details";
import { Model } from "./app/pages/Model";
import { Routine } from "./app/pages/Routine";
import { Rules, RulesVersion } from "./app/pages/Rules";
import { Soon } from "./app/pages/Soon";
import { Connect } from "./app/pages/Connect";
import { SkillFile, SkillFiles } from "./app/pages/SkillFiles";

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
  // A bot deleted while its screens are open, here or on another device:
  // they close, as the Rust app's `close_bot_screens` does.
  const deleted = follow(Session.deletions(), { bot: null, serial: 0 }, () => ({ bot: null, serial: 0 }));
  effect(() => {
    const bot = deleted().bot;
    if (!bot) return;
    const kept = untracked(() => stack.routes()).filter((route) => !("bot" in route) || route.bot !== bot);
    if (kept.length !== untracked(() => stack.routes()).length) stack.setRoutes(kept);
  });
  return (
    <View class="flex-1">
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
            case "search":
              return <ChatSearch bot={route.bot} />;
            case "match":
              return <Match bot={route.bot} item={route.item} seq={route.seq} />;
            case "mail":
              return <Email mail={route.mail} title={route.subject} />;
            case "skill-files":
              return <SkillFiles bot={route.bot} askKey={route.key} title={route.title} />;
            case "skill-file":
              return <SkillFile path={route.path} body={route.body} />;
            case "add-server":
              return <Connect first={false} />;
            // Presented in the form sheet (`nav().push` diverts them).
            case "new-bot":
            case "edit-bot":
              return <Soon title="" />;
            case "categories":
              return <CategoryList />;
            case "category":
              return <CategoryEditorPage route={route} />;
            case "category-picker":
              return <CategoryPickerPage bot={route.bot} />;
          }
        }}
      </NavStack>
      <FormSheet />
    </View>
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

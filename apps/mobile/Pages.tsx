// One page of the app on its own, for `App.test.tsx`: the saved server's
// stack with the route storage's `route` holds pushed on it, since the test
// runner cannot press header buttons or open their menus.
import { mount, signal, Storage, View } from "nsh";
import { NavStack } from "nsh/base";
import { Window } from "nsh/desktop";
import { Session } from "else-native";
import { ready } from "else-native/session";
import { nav, newStack, type Route } from "./app/nav";
import { FormSheet } from "./app/pages/BotForm";
import { CategoryEditorPage, CategoryList, CategoryPickerPage } from "./app/pages/Categories";

const started = signal(false);
Promise.all([ready, Session.resume().catch(() => false)]).finally(() => started.set(true));

function Pages() {
  const stack = newStack();
  Storage.getItem("route").then((route) => {
    if (route) nav().push(JSON.parse(route) as Route);
  });
  return (
    <View class="flex-1">
      <NavStack state={stack} class="flex-1">
        {(route) => {
          switch (route.name) {
            case "categories":
              return <CategoryList />;
            case "category":
              return <CategoryEditorPage route={route} />;
            case "category-picker":
              return <CategoryPickerPage bot={route.bot} />;
            default:
              return <View class="flex-1 bg-background" />;
          }
        }}
      </NavStack>
      <FormSheet />
    </View>
  );
}

mount(() => (
  <Window id="main" title="Pages" defaultSize={{ width: 402, height: 874 }}>
    {() => (started() ? <Pages /> : null)}
  </Window>
));

// A bare app over else-native's TSX exports, for App.test.tsx: the connect
// form, then the connected server and its bots.
import { mount, Text, View } from "nsh";
import { Input } from "nsh/base";
import { Window } from "nsh/desktop";
import { Session } from "else-native";
import { bots, connectForm, link } from "else-native/session";

await Session.resume();

function Connect() {
  const form = connectForm();
  return (
    <View class="gap-2 p-4">
      <Input testID="address" value={form.address()} onChange={(e) => form.address.set(e.value)} />
      <Input testID="key" value={form.key()} onChange={(e) => form.key.set(e.value)} />
      <View role="button" onPress={form.submit}>
        <Text>{form.checking() ? "Checking…" : "Connect"}</Text>
      </View>
      {form.problem() && <Text>{form.problem()}</Text>}
    </View>
  );
}

function Connected() {
  // Stops when this screen goes.
  Session.follow();
  return (
    <View class="gap-2 p-4">
      <Text>{`Server ${link().origin}`}</Text>
      <Text>{`Live ${link().live}`}</Text>
      <Text>{`Bots ${bots().length}`}</Text>
    </View>
  );
}

mount(() => (
  <Window id="main">{() => (link().origin ? <Connected /> : <Connect />)}</Window>
));

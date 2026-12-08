// A bare app over else-native's TSX exports, for App.test.tsx: the connect
// form, then the connected server and its bots.
import { computed, mount, Text, View } from "nsh";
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
  return (
    <View class="gap-2 p-4">
      <Text>{`Server ${link().origin}`}</Text>
      <Text>{`Live ${link().live}`}</Text>
      <Text>{`Bots ${bots().length}`}</Text>
      <View role="button" onPress={() => Session.switchTo("http://127.0.0.1:7")}>
        <Text>Switch</Text>
      </View>
      <View role="button" onPress={() => Session.disconnect()}>
        <Text>Disconnect</Text>
      </View>
    </View>
  );
}

// Only a change of server rebuilds the screen, not each change of its
// live connection.
const origin = computed(() => link().origin);

mount(() => (
  <Window id="main">{() => (origin() ? <Connected /> : <Connect />)}</Window>
));

// The cards a bot waits on the owner with: a question, a draft, a secret,
// a notice, a skill or a connection.
import { Text, View } from "nsh";
import type { AskItem } from "else-native";

export function AskCard(props: { bot: string; ask: AskItem }) {
  return (
    <View class="mx-4 my-2 rounded-2xl border border-border bg-card p-4">
      <Text class="text-[15px] text-muted-foreground">{`Waiting on you (${props.ask.kind})`}</Text>
    </View>
  );
}

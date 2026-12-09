// A bot asking to connect an account: an MCP server's sign-in or an inbox.
// The sign-in runs in Rust (`Cards`); the card follows where it is.
import { signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { type AskItem, Cards } from "else-native";
import { CardButton, Eyebrow, Frame, Title } from "./AskCard";

export function ConnectionCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const card = () => ask().connection;
  // The password leaves the field with the request.
  const password = signal("");
  const press = () => {
    const typed = card()?.password ? password() : "";
    password.set("");
    Cards.connectionPress(props.bot, ask().key, typed);
  };
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Title text={ask().title} />
      <If when={card()?.context}>
        {(context) => <Text class="text-[13px] leading-5 text-muted-foreground">{context()}</Text>}
      </If>
      <If when={card()?.account}>
        {(account) => <Text class="select-text text-[13px] text-foreground">{account()}</Text>}
      </If>
      <If
        when={card()?.action}
        else={<Text class="text-[13px] text-muted-foreground">{card()?.working ?? ""}</Text>}
      >
        {(label) => (
          <View class="gap-2">
            <If when={card()?.password}>
              <Input
                masked
                value={password()}
                onChange={({ value }) => password.set(value)}
                autoCapitalize="none"
                autoCorrect={false}
                placeholder="App-specific password"
                accessibilityLabel="App-specific password"
                class="h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground focus:border-ring"
              />
            </If>
            <View class="flex-row flex-wrap justify-end gap-2">
              <If when={card()?.canDecline}>
                <CardButton
                  label="Decline"
                  fill="plain-destructive"
                  onPress={() => Cards.declineConnection(props.bot, ask().key)}
                />
              </If>
              <CardButton label={label()} fill="prominent" onPress={press} />
            </View>
          </View>
        )}
      </If>
      <If when={card()?.note}>
        {(note) => (
          <Text
            class={`text-xs leading-[18px] ${card()?.noteFailed ? "text-destructive" : "text-muted-foreground"}`}
          >
            {note()}
          </Text>
        )}
      </If>
    </Frame>
  );
}

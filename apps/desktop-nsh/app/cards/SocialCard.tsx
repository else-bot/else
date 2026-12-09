// A bot asking for a Telegram, Discord or WhatsApp connection. Telegram
// and Discord take a bot token; WhatsApp links the owner's account as a
// device through a code scanned in WhatsApp. A connection the server
// already has can be used instead. The requests and the pairing are Rust's
// (`Cards`).
import { openUrl, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { type AskItem, Cards, type PairingItem, QrCode } from "else-native";
import { CardButton, Eyebrow, Failure, Frame, Title } from "./AskCard";

export function SocialCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const social = () => ask().social!;
  const idle = () => !ask().busy;
  // The token leaves the field with the request.
  const token = signal("");
  const connect = () => {
    const typed = token().trim();
    token.set("");
    Cards.connectSocial(props.bot, ask().key, typed);
  };
  const decline = () => Cards.declineSocial(props.bot, ask().key);
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Title text={ask().title} />
      <Text class="text-[13px] leading-5 text-foreground">{social().reason}</Text>
      <Text class="text-xs leading-[18px] text-muted-foreground">{social().help}</Text>
      <If
        when={social().pairs}
        else={
          <View class="gap-2">
            <Input
              masked
              value={token()}
              onChange={({ value }) => token.set(value)}
              autoCapitalize="none"
              autoCorrect={false}
              placeholder="Bot token"
              accessibilityLabel={social().tokenLabel}
              class="h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground focus:border-ring"
            />
            <If when={social().portalLabel}>
              {(label) => (
                <View class="flex-row">
                  <CardButton
                    label={label()}
                    fill="plain"
                    onPress={() => {
                      const url = social().portalUrl;
                      if (url) openUrl(url).catch(() => {});
                    }}
                  />
                </View>
              )}
            </If>
            <View class="flex-row flex-wrap justify-end gap-2">
              <CardButton label="Decline" fill="plain-destructive" enabled={idle()} onPress={decline} />
              <CardButton
                label="Connect"
                fill="prominent"
                enabled={idle() && token().trim() !== ""}
                onPress={connect}
              />
            </View>
          </View>
        }
      >
        <Pairing bot={props.bot} ask={ask()} pairing={social().pairing!} />
      </If>
      <If when={social().reuse.length > 0}>
        <View class="gap-2">
          <Text class="text-xs font-semibold text-muted-foreground">Or use one already connected</Text>
          {social().reuse.map((connection) => (
            <View class="flex-row">
              <CardButton
                label={connection.label}
                fill="plain"
                enabled={idle()}
                onPress={() => Cards.useConnection(props.bot, ask().key, connection.id)}
              />
            </View>
          ))}
        </View>
      </If>
      <If when={social().createProblem}>
        {(message) => <Text class="text-xs leading-[18px] text-destructive">{message()}</Text>}
      </If>
      <Failure ask={ask()} />
    </Frame>
  );
}

/** WhatsApp: a code to scan in WhatsApp → Linked devices, renewed by the
 * server until scanned; then Finish records the linked account. */
function Pairing(props: { bot: string; ask: AskItem; pairing: PairingItem }) {
  const pairing = () => props.pairing;
  const idle = () => !props.ask.busy;
  const again = () => Cards.newPairing(props.bot, props.ask.key);
  return (
    <View class="gap-2">
      <View>
        {() => {
          switch (pairing().state) {
            case "starting":
              return <Text class="text-[13px] text-muted-foreground">Getting a code…</Text>;
            case "code":
              return (
                <View class="items-center gap-2">
                  <QrCode code={pairing().code ?? ""} size={220} />
                  <Text class="text-center text-xs leading-[18px] text-muted-foreground">
                    {pairing().help ?? ""}
                  </Text>
                </View>
              );
            case "paired":
              return (
                <View class="gap-2">
                  <Text class="text-[13px] text-foreground">{pairing().linked ?? ""}</Text>
                  <View class="flex-row">
                    <CardButton
                      label="Finish"
                      fill="prominent"
                      enabled={idle()}
                      onPress={() => Cards.useConnection(props.bot, props.ask.key, pairing().connection ?? "")}
                    />
                  </View>
                </View>
              );
            case "expired":
              return (
                <View class="gap-2">
                  <Text class="text-[13px] text-muted-foreground">The code expired before it was scanned.</Text>
                  <View class="flex-row">
                    <CardButton label="New code" fill="prominent" onPress={again} />
                  </View>
                </View>
              );
            case "failed":
              return (
                <View class="gap-2">
                  <Text class="text-[13px] text-destructive">{pairing().message ?? ""}</Text>
                  <View class="flex-row">
                    <CardButton label="Try again" fill="prominent" onPress={again} />
                  </View>
                </View>
              );
            default:
              return (
                <Text class="text-[13px] text-muted-foreground">This pairing state is not supported by this app.</Text>
              );
          }
        }}
      </View>
      <If when={pairing().error}>
        {(message) => <Text class="text-xs text-destructive">{message()}</Text>}
      </If>
      <View class="flex-row">
        <CardButton
          label="Decline"
          fill="plain-destructive"
          enabled={idle()}
          onPress={() => Cards.declineSocial(props.bot, props.ask.key)}
        />
      </View>
    </View>
  );
}

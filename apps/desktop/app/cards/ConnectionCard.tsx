// A bot asking to connect an account, as the GPUI card draws it: an MCP
// server's sign-in or an inbox, with where it points and who asked, a status
// pill, the sign-in's steps, what connecting gives, Reopen browser while it
// signs in, and the main button. The
// sign-in runs in Rust (`Cards`); the card follows where it is.
import { signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { type AskItem, Cards, type ConnectionCard as Connection } from "else-native";
import { Button } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Icon, type IconName } from "../ui/Icon";
import { CardButton, Frame, Note } from "./CardParts";

const PILL: Record<string, string> = {
  danger: "border-destructive/30 bg-destructive/8 text-destructive",
  warning: "border-warning/30 bg-warning/8 text-warning",
  info: "border-primary/30 bg-primary/8 text-primary",
  success: "border-success/30 bg-success/8 text-success",
  muted: "border-border bg-muted/40 text-muted-foreground",
};

const BAR: Record<string, string> = { done: "bg-success", now: "bg-primary", later: "bg-border" };
const STEP: Record<string, string> = {
  done: "text-muted-foreground",
  now: "text-foreground",
  later: "text-muted-foreground/70",
};

export function ConnectionCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const card = (): Connection => ask().connection!;
  // The password leaves the field with the request.
  const password = signal("");
  const press = () => {
    const typed = card().password ? password() : "";
    password.set("");
    Cards.connectionPress(props.bot, ask().key, typed);
  };
  return (
    <Frame>
      <View class="flex-row items-center gap-3">
        <View class="size-9 items-center justify-center rounded-[9px] bg-muted">
          <Icon name={card().icon as IconName} tone="muted" size="md" />
        </View>
        <View class="flex-1 gap-0.5">
          <Text class="text-sm font-semibold text-foreground">{ask().title}</Text>
          <Note text={card().source} />
        </View>
        <View class={`rounded-full border px-2 ${PILL[card().status.tone] ?? PILL.muted}`}>
          <Text class="text-xs">{card().status.working ? `${card().status.label}…` : card().status.label}</Text>
        </View>
      </View>
      <If when={card().context}>
        {(context) => <Text class="text-sm leading-5 text-muted-foreground">{context()}</Text>}
      </If>
      <If when={card().error}>
        {(error) => (
          <View class="rounded-(--radius) bg-destructive/8 px-3 py-2">
            <Text class="text-xs leading-[18px] text-destructive">{error()}</Text>
          </View>
        )}
      </If>
      <If when={card().steps.length > 0}>
        <View class="flex-row gap-1.5">
          {card().steps.map((step) => (
            <View class="flex-1 gap-1.5">
              <View class={`h-[3px] rounded-full ${BAR[step.state]}`} />
              <View class="flex-row items-center gap-1">
                <If when={step.state === "done"}>
                  <Icon name="check" tone="muted" size="xs" />
                </If>
                <Text class={`truncate text-xs ${STEP[step.state]}`}>{step.label}</Text>
              </View>
            </View>
          ))}
        </View>
      </If>
      <If when={card().facts.length > 0}>
        <View class="gap-1.5 rounded-(--radius) bg-background px-3 py-2.5">
          <If when={card().facts[0]?.label === "Account"}>
            <Fact label="Account" value={card().facts[0].value} />
          </If>
          <If when={card().scopes.length > 0}>
            <View class="flex-row items-start gap-3">
              <Text class="w-[76px] text-xs text-muted-foreground">Scopes</Text>
              <View class="flex-1 flex-row flex-wrap gap-1">
                {card().scopes.map((scope) => (
                  <View class="rounded-[5px] bg-muted px-1.5">
                    <Text class="font-mono text-xs text-foreground">{scope}</Text>
                  </View>
                ))}
              </View>
            </View>
          </If>
          {card()
            .facts.filter((fact) => fact.label !== "Account")
            .map((fact) => (
              <Fact label={fact.label} value={fact.value} />
            ))}
        </View>
      </If>
      <If when={card().password}>
        <Input
          masked
          value={password()}
          onChange={({ value }) => password.set(value)}
          autoCapitalize="none"
          autoCorrect={false}
          placeholder="App-specific password"
          accessibilityLabel="App-specific password"
          class="h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground"
        />
      </If>
      <View class="flex-row flex-wrap items-center gap-2">
        <View class="flex-1">
          <If when={!card().error && card().note}>{(note) => <Note text={note() as string} />}</If>
          <If when={!card().action && card().working}>{(working) => <Note text={working() as string} />}</If>
        </View>
        <If when={card().canDecline}>
          <CardButton label="Cancel" fill="plain" onPress={() => Cards.declineConnection(props.bot, ask().key)} />
        </If>
        {/* While signing in: open the provider's page again, as the GPUI
            card offers once it has opened. */}
        <If when={card().reopen != null}>
          <Button
            label="Reopen browser"
            icon="external-link"
            variant="ghost"
            disabled={!card().reopen}
            onPress={() =>
              Cards.reopenSignIn(props.bot, ask().key).catch(alertProblem("Couldn't open the sign-in page"))
            }
          />
        </If>
        <If when={card().action}>{(label) => <CardButton label={label()} fill="prominent" onPress={press} />}</If>
      </View>
    </Frame>
  );
}

function Fact(props: { label: string; value: string }) {
  return (
    <View class="flex-row items-start gap-3">
      <Text class="w-[76px] text-xs text-muted-foreground">{props.label}</Text>
      <Text class="flex-1 text-xs text-foreground">{props.value}</Text>
    </View>
  );
}

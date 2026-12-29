// A bot's request to install a skill: what it is and where it comes from,
// its files to review, who may use it, the keys it needs, then Install or
// Decline. The request and its wording are Rust's (`Cards`).
import { Image, signal, Text, token, View } from "nsh";
import { Button, Input } from "nsh/base";
import { Haptics } from "nsh/mobile";
import { type AskItem, Cards } from "else-native";
import checkmark from "../../../assets/checkmark.svg";
import { nav } from "../../nav";
import { CardButton, Eyebrow, Failure, Frame, Title } from "./CardParts";

export function SkillCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const skill = () => ask().skill!;
  // The keys typed; they leave the fields with the request. A lost
  // install's resend goes as it was sent, whatever the fields hold.
  const typed = signal<Record<string, string>>({});
  const idle = () => !ask().busy;
  const install = async () => {
    const keys = skill().keys.map((name) => ({ name, value: typed()[name] ?? "" }));
    // Keys filled in only partly stay, and the card says why.
    if (await Cards.installSkill(props.bot, ask().key, keys)) typed.set({});
  };
  const decline = () => {
    typed.set({});
    Cards.declineSkill(props.bot, ask().key);
  };
  const pick = (scope: "all" | "bot") => {
    Haptics.selection();
    if (idle()) Cards.setSkillScope(props.bot, ask().key, scope);
  };
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Title text={ask().title} />
      <Text class="text-[15px] leading-5 text-foreground">{skill().description}</Text>
      <If when={skill().why}>
        {(why) => <Text class="text-[15px] leading-5 text-muted-foreground">{why()}</Text>}
      </If>
      <Text class="select-text font-mono text-[13px] text-muted-foreground">{skill().source}</Text>
      <Text class="text-[13px] text-muted-foreground">{skill().files}</Text>
      <If when={skill().scripts}>
        {(scripts) => <Text class="text-[13px] font-semibold text-warning">{scripts()}</Text>}
      </If>
      <View class="flex-row">
        <CardButton
          label="Review files"
          fill="plain"
          onPress={() =>
            nav().push({ name: "skill-files", bot: props.bot, key: ask().key, title: ask().title })
          }
        />
      </View>
      <Text class="text-[13px] font-semibold text-muted-foreground">Who can use it</Text>
      <View class="overflow-hidden rounded-[10px] bg-muted">
        <ScopeRow label="All bots" picked={skill().scope === "all"} onPress={() => pick("all")} />
        <View class="ml-4 h-[0.5px] bg-border" />
        <ScopeRow label={skill().only} picked={skill().scope === "bot"} onPress={() => pick("bot")} />
      </View>
      <If when={skill().keys.length > 0}>
        <View class="gap-3">
          {skill().keys.map((name) => (
            <View class="gap-1">
              <Text class="font-mono text-[13px] text-muted-foreground">{name}</Text>
              <Input
                masked
                value={typed()[name] ?? ""}
                onChange={({ value }) => typed.set({ ...typed(), [name]: value })}
                autoCapitalize="none"
                autoCorrect={false}
                accessibilityLabel={name}
                class="min-h-10 rounded-[10px] bg-muted px-3 text-[15px] text-foreground"
              />
            </View>
          ))}
          <Text class="text-[13px] leading-[18px] text-muted-foreground">{skill().keysNote ?? ""}</Text>
        </View>
      </If>
      <View class="flex-row gap-2">
        <CardButton label="Decline" fill="plain-destructive" enabled={idle()} onPress={decline} />
        <CardButton label={skill().installLabel} fill="prominent" enabled={idle()} onPress={install} />
      </View>
      <Failure ask={ask()} />
    </Frame>
  );
}

/** One option of who may use it, with a checkmark when picked. */
function ScopeRow(props: { label: string; picked: boolean; onPress: () => void }) {
  return (
    <Button
      onPress={props.onPress}
      accessibilityLabel={props.label}
      accessibilityState={{ selected: props.picked }}
      class="min-h-11 flex-row items-center px-4 py-[11px]"
    >
      <Text class="flex-1 text-[17px] text-foreground">{props.label}</Text>
      <If when={props.picked}>
        <Image
          src={checkmark}
          class="size-4"
          style={{ tintColor: token("primary") }}
          accessibilityLabel="Selected"
        />
      </If>
    </Button>
  );
}

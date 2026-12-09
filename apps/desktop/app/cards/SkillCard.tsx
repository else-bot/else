// A bot's request to install a skill: what it is and where it comes from,
// its files to review, who may use it, the keys it needs, then Install or
// Decline. The request and its wording are Rust's (`Cards`).
import { signal, Text, View } from "nsh";
import { Button as BaseButton, Input } from "nsh/base";
import { type AskItem, Cards } from "else-native";
import { Icon } from "../ui/Icon";
import { SkillFilesDialog } from "./SkillFilesDialog";
import { CardButton, Eyebrow, Failure, Frame, Title } from "./AskCard";

export function SkillCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const skill = () => ask().skill!;
  // The keys typed; they leave the fields with the request. A lost
  // install's resend goes as it was sent, whatever the fields hold.
  const typed = signal<Record<string, string>>({});
  const idle = () => !ask().busy;
  const reviewing = signal(false);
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
    if (idle()) Cards.setSkillScope(props.bot, ask().key, scope);
  };
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Title text={ask().title} />
      <Text class="text-[13px] leading-5 text-foreground">{skill().description}</Text>
      <If when={skill().why}>
        {(why) => <Text class="text-[13px] leading-5 text-muted-foreground">{why()}</Text>}
      </If>
      <Text class="select-text font-mono text-xs text-muted-foreground">{skill().source}</Text>
      <Text class="text-xs text-muted-foreground">{skill().files}</Text>
      <If when={skill().scripts}>
        {(scripts) => <Text class="text-[11px] font-semibold tracking-wide text-warning">{scripts()}</Text>}
      </If>
      <View class="flex-row">
        <CardButton
          label="Review files"
          fill="plain"
          onPress={() => reviewing.set(true)}
        />
      </View>
      <Text class="text-xs font-semibold text-muted-foreground">Who can use it</Text>
      <View class="overflow-hidden rounded-(--radius) border border-border bg-background">
        <ScopeRow label="All bots" picked={skill().scope === "all"} onPress={() => pick("all")} />
        <View class="h-px bg-border" />
        <ScopeRow label={skill().only} picked={skill().scope === "bot"} onPress={() => pick("bot")} />
      </View>
      <If when={skill().keys.length > 0}>
        <View class="gap-3">
          {/* Kept by name: a new card state must not recreate a field being typed in. */}
          <Each of={skill().keys}>
            {(name) => (
              <View class="gap-1">
                <Text class="font-mono text-xs text-muted-foreground">{name()}</Text>
                <Input
                  masked
                  value={typed()[name()] ?? ""}
                  onChange={({ value }) => typed.set({ ...typed(), [name()]: value })}
                  autoCapitalize="none"
                  autoCorrect={false}
                  accessibilityLabel={name()}
                  class="h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground focus:border-ring"
                />
              </View>
            )}
          </Each>
          <Text class="text-xs leading-[18px] text-muted-foreground">{skill().keysNote ?? ""}</Text>
        </View>
      </If>
      <View class="flex-row flex-wrap justify-end gap-2">
        <CardButton label="Decline" fill="plain-destructive" enabled={idle()} onPress={decline} />
        <CardButton label={skill().installLabel} fill="prominent" enabled={idle()} onPress={install} />
      </View>
      <Failure ask={ask()} />
      <If when={reviewing()}>
        <SkillFilesDialog bot={props.bot} askKey={ask().key} title={ask().title} onClose={() => reviewing.set(false)} />
      </If>
    </Frame>
  );
}

/** One option of who may use it, with a check when picked. */
function ScopeRow(props: { label: string; picked: boolean; onPress: () => void }) {
  return (
    <BaseButton
      onPress={props.onPress}
      accessibilityLabel={props.label}
      accessibilityState={{ selected: props.picked }}
      class="cursor-pointer flex-row items-center px-3 py-2 hover:bg-hover"
    >
      <Text class="flex-1 text-[13px] text-foreground">{props.label}</Text>
      <If when={props.picked}>
        <Icon name="check" tone="primary" label="Selected" />
      </If>
    </BaseButton>
  );
}

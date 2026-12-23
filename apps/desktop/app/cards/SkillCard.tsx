// A bot's request to install a skill: what it is and where it comes from,
// its files to review, who may use it, the keys it needs, then Install or
// Decline. Primary+Enter installs and Escape declines while the focus is in
// the card, as in the GPUI app (Escape not while a key is typed in). The
// request and its wording are Rust's (`Cards`).
import { type InputRef, keymap, signal, Text, View } from "nsh";
import { Button as BaseButton, Input } from "nsh/base";
import { type AskItem, Cards } from "else-native";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { SkillFilesDialog } from "./SkillFilesDialog";
import { CardButton, Eyebrow, Failure, Frame, isMultiline, pastedLabel, Title } from "./CardParts";

export function SkillCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const skill = () => ask().skill!;
  // The keys typed; they leave the fields with the request. A lost
  // install's resend goes as it was sent, whatever the fields hold.
  const typed = signal<Record<string, string>>({});
  // A key pasted over several lines (a private key) is kept whole and
  // hidden, as the secret card keeps one.
  const pasted = signal<Record<string, string>>({});
  const fields: Record<string, InputRef | undefined> = {};
  const value = (name: string) => pasted()[name] ?? typed()[name] ?? "";
  const idle = () => !ask().busy;
  const reviewing = signal(false);
  const focused = signal(false);
  const clear = () => {
    typed.set({});
    pasted.set({});
  };
  const install = async () => {
    if (!idle()) return;
    const keys = skill().keys.map((name) => ({ name, value: value(name) }));
    // Keys filled in only partly stay, and the card says why.
    if (await Cards.installSkill(props.bot, ask().key, keys)) clear();
  };
  const decline = () => {
    if (!idle()) return;
    clear();
    Cards.declineSkill(props.bot, ask().key);
  };
  // Declining is final: Escape while a key is typed in would lose it.
  const escape = () => {
    if (skill().keys.every((name) => value(name) === "")) decline();
  };
  const paste = (name: string, text: string) => {
    if (isMultiline(text)) {
      typed.set({ ...typed(), [name]: "" });
      pasted.set({ ...pasted(), [name]: text });
    } else {
      fields[name]?.insertText(text);
    }
  };
  const replace = (name: string) => {
    const { [name]: _, ...rest } = pasted();
    pasted.set(rest);
  };
  const pick = (scope: "all" | "bot") => {
    if (idle()) Cards.setSkillScope(props.bot, ask().key, scope);
  };
  return (
    <View onFocusIn={() => focused.set(true)} onFocusOut={() => focused.set(false)}>
      <Frame>
        {/* Not while the files dialog is open: its Escape only closes it. */}
        <If when={focused() && !reviewing()}>
          <CardKeys install={install} decline={escape} />
        </If>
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
        <If when={skill().needs.length > 0}>
          <View class="flex-row flex-wrap gap-2">
            {skill().needs.map((need) => (
              <View class="rounded-full border border-border px-2 py-0.5">
                <Text class="text-xs text-muted-foreground">{need}</Text>
              </View>
            ))}
          </View>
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
                  <If
                    when={pasted()[name()]}
                    else={
                      <Input
                        ref={(ref) => (fields[name()] = ref)}
                        masked
                        value={typed()[name()] ?? ""}
                        onChange={({ value }) => typed.set({ ...typed(), [name()]: value })}
                        pasteBehavior="report"
                        onPaste={(e) => paste(name(), e.text)}
                        placeholder={`Paste or type ${name()}`}
                        autoCapitalize="none"
                        autoCorrect={false}
                        accessibilityLabel={name()}
                        disabled={!idle()}
                        class="h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground"
                      />
                    }
                  >
                    {(text) => (
                      <View class="flex-row items-center gap-2">
                        <Text class="text-[13px] text-foreground">{pastedLabel(text())}</Text>
                        <Button
                          label="Replace"
                          size="sm"
                          variant="ghost"
                          disabled={!idle()}
                          onPress={() => replace(name())}
                        />
                      </View>
                    )}
                  </If>
                </View>
              )}
            </Each>
            <Text class="text-xs leading-[18px] text-muted-foreground">{skill().keysNote ?? ""}</Text>
          </View>
        </If>
        <View class="flex-row flex-wrap justify-end gap-2">
          <CardButton label="Decline" fill="plain-destructive" shortcut="escape" enabled={idle()} onPress={decline} />
          <CardButton
            label={skill().installLabel}
            fill="prominent"
            shortcut="mod+enter"
            enabled={idle()}
            onPress={install}
          />
        </View>
        <Failure ask={ask()} />
        <If when={reviewing()}>
          <SkillFilesDialog bot={props.bot} askKey={ask().key} title={ask().title} onClose={() => reviewing.set(false)} />
        </If>
      </Frame>
    </View>
  );
}

/** The card's keys while the focus is in it. */
function CardKeys(props: { install: () => void; decline: () => void }) {
  keymap.bind("mod+enter", () => props.install(), { when: "always", overFocused: true });
  keymap.bind("escape", () => props.decline(), { when: "always", overFocused: true });
  return null;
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

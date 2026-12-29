// The cards a bot waits on the owner with: a question, a draft, a secret, a
// notice, a skill, a connection. Each reflects the server: once settled, its
// turn's update replaces it with a receipt. Their requests are Rust's
// (`Cards`), so a resend after a lost answer repeats the same request.
import { computed, signal, Text, untracked, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";
import { type AskItem, Cards } from "else-native";
import { showError } from "../../pages/Chat";
import { ConnectionCard } from "./ConnectionCard";
import { SkillCard } from "./SkillCard";
import { SocialCard } from "./SocialCard";

export function AskCard(props: { bot: string; ask: AskItem }) {
  // Made again only for another card, as a reused cell shows; an update of
  // this one reaches it through its props. A settled card's line can go
  // before its view does: it keeps the last card meanwhile.
  const ask = computed<AskItem>((previous) => props.ask ?? previous!);
  const shape = computed(() => (ask() ? `${ask().kind}:${ask().key}` : ""));
  return <View>{() => (shape() ? untracked(() => card(props.bot, ask)) : null)}</View>;
}

function card(bot: string, ask: () => AskItem) {
  switch (ask().kind) {
    case "question":
      return <QuestionCard bot={bot} ask={ask()} />;
    case "draft":
      return <DraftCard bot={bot} ask={ask()} />;
    case "secret":
      return <SecretCard bot={bot} ask={ask()} />;
    case "notice":
      return <NoticeCard bot={bot} ask={ask()} />;
    case "skill":
      return <SkillCard bot={bot} ask={ask()} />;
    case "social":
      return <SocialCard bot={bot} ask={ask()} />;
    default:
      return <ConnectionCard bot={bot} ask={ask()} />;
  }
}

/** A card's frame: rounded, on the card color, with a hairline edge. */
export function Frame(props: { children: ReturnType<typeof View> | ReturnType<typeof View>[] }) {
  return <View class="mx-4 my-2 gap-3 rounded-2xl border border-border bg-card p-4">{props.children}</View>;
}

export function Eyebrow(props: { label: string }) {
  return <Text class="text-[13px] font-semibold text-warning">{props.label}</Text>;
}

export function Title(props: { text: string }) {
  return <Text class="text-[17px] leading-[22px] font-semibold text-foreground">{props.text}</Text>;
}

/** Why the card's last request did not go through. */
export function Failure(props: { ask: AskItem }) {
  return (
    <If when={props.ask.problem}>
      {(message) => <Text class="text-[13px] leading-[18px] text-destructive">{message()}</Text>}
    </If>
  );
}

export type Fill = "prominent" | "prominent-destructive" | "plain" | "plain-destructive";

/** A full-width button: filled for the main action, plain for the others,
 * red for one that cannot be undone. Disabled, screen readers say it is
 * dimmed. */
export function CardButton(props: { label: string; fill: Fill; enabled?: boolean; onPress: () => void }) {
  const filled = () => props.fill.startsWith("prominent");
  const destructive = () => props.fill.endsWith("destructive");
  const background = () => (filled() ? (destructive() ? "bg-destructive" : "bg-primary") : "bg-muted");
  const color = () => (filled() ? "text-primary-foreground" : destructive() ? "text-destructive" : "text-primary");
  return (
    <Button
      onPress={props.onPress}
      disabled={props.enabled === false}
      class={`min-h-11 flex-1 items-center justify-center rounded-xl px-3 active:opacity-70 disabled:opacity-45 ${background()}`}
    >
      <Text class={`text-center text-[17px] font-semibold ${color()}`}>{props.label}</Text>
    </Button>
  );
}

/** A question's choices: one tap answers, or several picks and Submit. */
function QuestionCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const question = () => ask().question!;
  const picked = signal<string[]>([]);
  const idle = () => !ask().busy;
  const answer = (choices: string[]) => Cards.answerQuestion(props.bot, ask().key, choices);
  const toggle = (id: string) =>
    picked.set(picked().includes(id) ? picked().filter((p) => p !== id) : [...picked(), id]);
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Title text={ask().title} />
      <If when={question().ruleUpdate}>
        {(rule) => (
          <View class="gap-2">
            <Text class="text-[13px] leading-[18px] text-muted-foreground">
              {`Passed on by ${rule().fromBotName} (not verified as your words): "${rule().relayedWords}"`}
            </Text>
            <View class="rounded-[10px] bg-muted p-3">
              {rule().diff.map((line) => (
                <Text
                  class={`font-mono text-[13px] leading-[18px] ${
                    line.op === "add"
                      ? "text-success"
                      : line.op === "remove"
                        ? "text-destructive"
                        : "text-muted-foreground"
                  }`}
                >
                  {`${line.op === "add" ? "+" : line.op === "remove" ? "-" : " "} ${line.text}`}
                </Text>
              ))}
            </View>
          </View>
        )}
      </If>
      <If when={question().context}>
        {(context) => <Text class="text-[15px] leading-5 text-muted-foreground">{context()}</Text>}
      </If>
      <View class="gap-2">
        {question().choices.map((choice) =>
          question().multiple ? (
            <CardButton
              label={`${picked().includes(choice.id) ? "✓ " : ""}${choice.label}`}
              fill="plain"
              enabled={idle()}
              onPress={() => toggle(choice.id)}
            />
          ) : (
            <CardButton
              label={choice.label}
              fill={choice.fill as Fill}
              enabled={idle()}
              onPress={() => answer([choice.id])}
            />
          ),
        )}
      </View>
      <If when={question().multiple}>
        <CardButton
          label="Submit"
          fill="prominent"
          enabled={idle() && picked().length > 0}
          onPress={() => answer(picked())}
        />
      </If>
      <Failure ask={ask()} />
    </Frame>
  );
}

/** A draft to review: read it, edit its text, send it or discard it. */
function DraftCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const draft = () => ask().draft!;
  const editing = signal(false);
  const subject = signal("");
  const body = signal("");
  const idle = () => !ask().busy;
  const savesAtEdit = signal(0);
  // The version the editor opened on: a draft changed since is refused.
  const editVersion = signal(0);
  const edit = () => {
    if (!idle()) return;
    // A new edit starts afresh; it closes once a save beyond this count
    // was taken.
    Cards.resetCard(props.bot, ask().key);
    savesAtEdit.set(ask().saves);
    editVersion.set(draft().version);
    subject.set(draft().editSubject);
    body.set(draft().editBody);
    editing.set(true);
  };
  const save = async () => {
    const sent = await Cards.editDraft(
      props.bot,
      ask().key,
      editVersion(),
      draft().hasSubject ? subject() : null,
      body(),
    ).catch((error) => {
      showError("Couldn't save the draft")(error);
      return true;
    });
    // Nothing changed: nothing to wait for. Else the server's update shows
    // the saved version; the editor closes once it accepted the edit.
    if (!sent) editing.set(false);
  };
  const cancel = () => {
    Cards.resetCard(props.bot, ask().key);
    editing.set(false);
  };
  const send = async () => {
    // The version the owner confirms is the one on screen now: a draft
    // changed while the dialog is up is refused, not sent.
    const version = draft().version;
    const { action } = await AlertDialog.show({
      title: "Send it now?",
      description: `It goes to ${draft().confirmTo} exactly as shown.`,
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "send", label: "Send" },
      ],
    });
    if (action === "send") Cards.sendDraft(props.bot, ask().key, version).catch(showError("Couldn't send the draft"));
  };
  // A saved edit closes the editor: the card's count of saves grew since
  // it opened.
  const editorOpen = () => editing() && ask().saves === savesAtEdit();
  return (
    <If
      when={editorOpen()}
      else={
        <Frame>
          <View class="flex-row items-center justify-between">
            <Eyebrow label={ask().eyebrow} />
            <Button onPress={edit} accessibilityLabel="Edit draft" class="px-2 py-1 active:opacity-50">
              <Text class={`text-[15px] font-semibold text-primary ${idle() ? "" : "opacity-45"}`}>Edit</Text>
            </Button>
          </View>
          <Title text={ask().title} />
          <If when={draft().provenance}>{(note) => <Text class="text-[15px] text-warning">{note()}</Text>}</If>
          <If when={draft().to}>{(to) => <Text class="text-[15px] text-muted-foreground">{`To ${to()}`}</Text>}</If>
          <If when={draft().cc}>{(cc) => <Text class="text-[15px] text-muted-foreground">{`Cc ${cc()}`}</Text>}</If>
          <If when={draft().bcc}>
            {(bcc) => <Text class="text-[15px] text-muted-foreground">{`Bcc ${bcc()}`}</Text>}
          </If>
          <If when={draft().subject}>
            {(line) => <Text class="text-[15px] font-semibold text-foreground">{line()}</Text>}
          </If>
          <View class="rounded-[10px] bg-muted p-3">
            <Text class="select-text text-[15px] leading-5 text-foreground">{draft().body}</Text>
          </View>
          <If when={draft().files.length > 0}>
            <Text class="text-[15px] text-foreground">{`Attached: ${draft().files.join(", ")}`}</Text>
          </If>
          <View class="flex-row gap-2">
            <CardButton
              label="Discard"
              fill="plain-destructive"
              enabled={idle()}
              onPress={() => Cards.discardDraft(props.bot, ask().key)}
            />
            <CardButton label="Send" fill="prominent" enabled={idle()} onPress={send} />
          </View>
          <If when={!draft().canApprove}>
            <Text class="text-[13px] leading-[18px] text-muted-foreground">
              The bot has finished its turn, so Send asks it in the chat to send this draft as it is.
            </Text>
          </If>
          <Failure ask={ask()} />
        </Frame>
      }
    >
      <Frame>
        <Eyebrow label="EDITING DRAFT" />
        <If when={draft().hasSubject}>
          <View class="gap-1">
            <Text class="text-[13px] text-muted-foreground">Subject</Text>
            <Input
              value={subject()}
              onChange={({ value }) => subject.set(value)}
              accessibilityLabel="Subject"
              class="min-h-10 rounded-[10px] bg-muted px-3 text-[15px] text-foreground"
            />
          </View>
        </If>
        <View class="gap-1">
          <Text class="text-[13px] text-muted-foreground">Message</Text>
          <Input
            multiline
            value={body()}
            onChange={({ value }) => body.set(value)}
            accessibilityLabel="Message"
            class="min-h-[120px] rounded-[10px] bg-muted p-3 text-[15px] leading-5 text-foreground"
          />
        </View>
        <View class="flex-row gap-2">
          <CardButton label="Cancel" fill="plain" enabled={idle()} onPress={cancel} />
          <CardButton label={ask().busy ? "Saving…" : "Save"} fill="prominent" enabled={idle()} onPress={save} />
        </View>
        <Failure ask={ask()} />
      </Frame>
    </If>
  );
}

/** A bot's request for credentials: one masked field per variable it named.
 * Save stores them in the server's vault, where every bot may use them; the
 * card never shows a stored value again. */
function SecretCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const secret = () => ask().secret!;
  const values = signal<Record<string, string>>({});
  const idle = () => !ask().busy;
  const complete = () => secret().env.every((name) => (values()[name] ?? "") !== "");
  const answer = (save: boolean) => {
    const entered = save ? secret().env.map((name) => ({ name, value: values()[name] ?? "" })) : null;
    // The values leave the fields with the request: a lost response never
    // leaves them on screen.
    values.set({});
    Cards.answerSecret(props.bot, ask().key, entered);
  };
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Title text={ask().title} />
      <Text class="text-[15px] leading-5 text-foreground">{secret().reason}</Text>
      <If when={secret().detail}>
        {(detail) => <Text class="text-[15px] leading-5 text-muted-foreground">{detail()}</Text>}
      </If>
      <If when={secret().site}>
        {(site) => <Text class="text-[15px] text-muted-foreground">{`For ${site()}`}</Text>}
      </If>
      <View class="gap-3">
        {secret().env.map((name) => (
          <View class="gap-1">
            <Text class="font-mono text-[13px] text-muted-foreground">{name}</Text>
            <Input
              masked
              value={values()[name] ?? ""}
              onChange={({ value }) => values.set({ ...values(), [name]: value })}
              autoCapitalize="none"
              autoCorrect={false}
              accessibilityLabel={name}
              class="min-h-10 rounded-[10px] bg-muted px-3 text-[15px] text-foreground"
            />
          </View>
        ))}
      </View>
      <Text class="text-[13px] text-muted-foreground">Saved in the server's vault, where every bot can use it.</Text>
      <View class="flex-row gap-2">
        <CardButton label="Decline" fill="plain-destructive" enabled={idle()} onPress={() => answer(false)} />
        <CardButton label="Save" fill="prominent" enabled={idle() && complete()} onPress={() => answer(true)} />
      </View>
      <Failure ask={ask()} />
    </Frame>
  );
}

/** The bot is blocked or needs a decision: its ask in its own words, what it
 * tried, and the owner's two ways to settle it. A reply goes to the bot that
 * asked, quoting the ask. */
function NoticeCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const notice = () => ask().notice!;
  const replying = signal(false);
  const words = signal("");
  const idle = () => !ask().busy;
  const reply = () => {
    const sent = words();
    return Cards.replyNotice(props.bot, ask().key, sent)
      // Only once the server took it, and only the words it carried: a
      // refused reply keeps its words, and words typed meanwhile stay.
      .then((taken) => taken && words() === sent && words.set(""))
      .catch(() => {});
  };
  return (
    <Frame>
      <Eyebrow label={ask().eyebrow} />
      <Text class="select-text text-[17px] leading-[22px] text-foreground">{ask().title}</Text>
      <If when={notice().tried}>
        {(tried) => <Text class="text-[15px] leading-5 text-muted-foreground">{`Tried: ${tried()}`}</Text>}
      </If>
      <If
        when={replying()}
        else={
          <View class="flex-row gap-2">
            <CardButton
              label="Mark handled"
              fill="plain"
              enabled={idle()}
              onPress={() => Cards.dismissNotice(props.bot, ask().key)}
            />
            <CardButton label="Reply" fill="prominent" enabled={idle()} onPress={() => replying.set(true)} />
          </View>
        }
      >
        <If
          when={notice().unconfirmedReply}
          else={
            <View class="gap-2">
              <Input
                multiline
                value={words()}
                onChange={({ value }) => words.set(value)}
                placeholder="Your answer"
                accessibilityLabel="Your answer"
                class="min-h-[60px] rounded-[10px] bg-muted p-3 text-[15px] leading-5 text-foreground"
              />
              <View class="flex-row gap-2">
                <CardButton label="Cancel" fill="plain" enabled={idle()} onPress={() => replying.set(false)} />
                <CardButton
                  label="Send"
                  fill="prominent"
                  enabled={idle() && words().trim() !== ""}
                  onPress={reply}
                />
              </View>
            </View>
          }
        >
          {(sent) => (
            <View class="gap-2">
              <Text class="rounded-[10px] bg-muted p-3 text-[15px] leading-5 text-foreground">{sent()}</Text>
              <CardButton label="Send again" fill="prominent" enabled={idle()} onPress={reply} />
            </View>
          )}
        </If>
      </If>
      <Failure ask={ask()} />
    </Frame>
  );
}

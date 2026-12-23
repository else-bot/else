// The cards a bot waits on the owner with, drawn for the desktop: a
// question, a draft, a secret, a notice, a skill, a connection. Each reflects the server: once settled, its
// turn's update replaces it with a receipt. Their requests are Rust's
// (`Cards`), so a resend after a lost answer repeats the same request.
import { computed, type InputRef, signal, Text, untracked, View } from "nsh";
import { AlertDialog, Button as BaseButton, Input } from "nsh/base";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { type AskItem, Cards, Chats, type WriteIn } from "else-native";
import { alertProblem } from "../ui/Dialog";
import { CardButton, CardContext, Eyebrow, Failure, Frame, Heading, Note, Title } from "./CardParts";
import { ApprovalCard } from "./ApprovalCard";
import { ConnectionCard } from "./ConnectionCard";
import { SkillCard } from "./SkillCard";
import { SocialCard } from "./SocialCard";

export function AskCard(props: { bot: string; ask: AskItem }) {
  // Made again only for another card, as a reused cell shows; an update of
  // this one reaches it through its props. A settled card's line can go
  // before its view does: it keeps the last card meanwhile.
  const ask = computed<AskItem>((previous?: AskItem) => props.ask ?? previous!);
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

/** A question's card. An approval keeps its buttons; a choice is a list of
 * lettered rows, as the GPUI card draws it: a press answers, or several
 * checked rows and Done; the row after the choices takes an answer of the
 * owner's own, sent as a message. */
function QuestionCard(props: { bot: string; ask: AskItem }) {
  return (
    <If when={props.ask.question!.approval} else={<ChoiceCard bot={props.bot} ask={props.ask} />}>
      <ApprovalCard bot={props.bot} ask={props.ask} />
    </If>
  );
}

function ChoiceCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const question = () => ask().question!;
  const picked = signal<string[]>([]);
  const idle = () => !ask().busy;
  const answer = (choices: string[]) => Cards.answerQuestion(props.bot, ask().key, choices);
  const toggle = (id: string) =>
    picked.set(picked().includes(id) ? picked().filter((p) => p !== id) : [...picked(), id]);
  return (
    <View class="my-2 gap-3 rounded-(--radius-lg) border border-border bg-card p-4" testID="question-card">
      <View class="flex-row items-start gap-3">
        <View class="h-[22px] justify-center">
          <Icon name="circle-question-mark" tone="muted" size="md" />
        </View>
        <Text class="flex-1 text-[15px] leading-[22px] font-semibold text-foreground">{ask().title}</Text>
      </View>
      <If when={question().context}>
        {(context) => <CardContext context={{ text: context(), markdown: question().contextMarkdown }} muted />}
      </If>
      <View>
        {/* Kept by choice: a tick or an update of the card keeps each row,
            and the write-in row below stays out of this list, so what is
            typed in it is never lost. */}
        <Each of={question().choices} key={(choice) => choice.id}>
          {(choice, at) => (
            <View class={`py-0.5 ${at() > 0 ? "border-t border-border" : ""}`}>
              <If
                when={question().multiple}
                else={
                  <LetterRow
                    letter={choice().letter}
                    label={choice().label}
                    enabled={idle()}
                    onPress={() => answer([choice().id])}
                  />
                }
              >
                <CheckRow
                  label={choice().label}
                  checked={picked().includes(choice().id)}
                  enabled={idle()}
                  onPress={() => toggle(choice().id)}
                />
              </If>
            </View>
          )}
        </Each>
        <If when={question().writeIn}>
          {(own) => (
            <View class={`py-0.5 ${question().choices.length > 0 ? "border-t border-border" : ""}`}>
              <WriteInRow bot={props.bot} writeIn={own()} enabled={idle()} />
            </View>
          )}
        </If>
      </View>
      <Failure ask={ask()} />
      <View class="flex-row items-center gap-3">
        <Text class="flex-1 text-xs leading-[18px] text-muted-foreground">{question().hint}</Text>
        <If when={question().multiple}>
          <Button
            label={`Done · ${picked().length} selected`}
            size="sm"
            variant="primary"
            disabled={!idle() || picked().length === 0}
            onPress={() => answer(picked())}
          />
        </If>
      </View>
    </View>
  );
}

/** The letter a row leads with. */
function KeyChip(props: { letter: string }) {
  return (
    <View class="size-5 items-center justify-center rounded-(--radius) bg-muted">
      <Text class="text-xs text-foreground/70">{props.letter}</Text>
    </View>
  );
}

/** A choice of a question taking one answer: a press answers it. */
function LetterRow(props: { letter: string; label: string; enabled: boolean; onPress: () => void }) {
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={!props.enabled}
      accessibilityLabel={`${props.letter}. ${props.label}`}
      class={`min-h-10 flex-row items-center gap-2.5 rounded-(--radius) px-2 py-1.5 disabled:opacity-45 ${
        props.enabled ? "cursor-pointer hover:bg-muted/50" : ""
      }`}
    >
      <KeyChip letter={props.letter} />
      <Text class="flex-1 text-sm text-foreground">{props.label}</Text>
    </BaseButton>
  );
}

/** A choice of a question taking several: a press checks it. */
function CheckRow(props: { label: string; checked: boolean; enabled: boolean; onPress: () => void }) {
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={!props.enabled}
      accessibilityLabel={props.label}
      accessibilityState={{ checked: props.checked }}
      class={`min-h-10 flex-row items-center gap-2.5 rounded-(--radius) px-3 py-2 disabled:opacity-45 ${
        props.checked ? "bg-primary/8" : props.enabled ? "hover:bg-muted/50" : ""
      } ${props.enabled ? "cursor-pointer" : ""}`}
    >
      <View
        class={`size-4 items-center justify-center rounded-[4px] border ${
          props.checked ? "border-primary bg-primary" : "border-input"
        }`}
      >
        <If when={props.checked}>
          <Icon name="check" tone="on-primary" size="xs" />
        </If>
      </View>
      <Text class="flex-1 text-sm text-foreground">{props.label}</Text>
    </BaseButton>
  );
}

/** The row for an answer of the owner's own: Enter or Send sends it as a
 * message, which skips the card as a new message does. */
function WriteInRow(props: { bot: string; writeIn: WriteIn; enabled: boolean }) {
  const words = signal("");
  const sending = signal(false);
  const send = () => {
    const sent = words().trim();
    if (!props.enabled || sending() || sent === "") return;
    sending.set(true);
    Chats.sendAnswer(props.bot, sent)
      // Only once the server took it, and only the words it carried.
      .then((taken) => taken && words().trim() === sent && words.set(""))
      .catch(alertProblem("Couldn't send your answer"))
      .finally(() => sending.set(false));
  };
  return (
    <View class="min-h-10 flex-row items-center gap-2.5 px-2 py-1">
      <If when={props.writeIn.letter}>{(letter) => <KeyChip letter={letter()} />}</If>
      <Input
        value={words()}
        onChange={({ value }) => words.set(value)}
        onSubmit={send}
        submitBehavior="submit"
        placeholder={props.writeIn.placeholder}
        accessibilityLabel="Your own answer"
        class="-ml-2.5 h-8 flex-1 rounded-(--radius) px-2.5 text-sm text-foreground hover:bg-muted/50 focus:bg-muted/50"
      />
      <If when={words().trim() !== ""}>
        <Button label="Send" size="sm" variant="primary" shortcut="enter" disabled={!props.enabled || sending()} onPress={send} />
      </If>
    </View>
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
      alertProblem("Couldn't save the draft")(error);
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
    if (action === "send") Cards.sendDraft(props.bot, ask().key, version).catch(alertProblem("Couldn't send the draft"));
  };
  const approveAlways = async () => {
    const version = draft().version;
    const { action } = await AlertDialog.show({
      title: "Approve always?",
      description: `It goes to ${draft().confirmTo} exactly as shown. ${draft().alwaysNote ?? ""}`.trim(),
      actions: [
        { id: "cancel", label: "Cancel", role: "cancel" },
        { id: "always", label: "Approve always" },
      ],
    });
    if (action === "always")
      Cards.approveDraftAlways(props.bot, ask().key, version).catch(alertProblem("Couldn't approve the draft"));
  };
  // The draft changed since the editor opened (another device edited it):
  // the edits stay until the owner loads the latest.
  const stale = () => editing() && draft().version !== editVersion();
  const loadLatest = () => {
    Cards.resetCard(props.bot, ask().key);
    editVersion.set(draft().version);
    subject.set(draft().editSubject);
    body.set(draft().editBody);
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
            <Button label="Edit" size="sm" variant="ghost" icon="pencil" disabled={!idle()} accessibilityLabel="Edit draft" onPress={edit} />
          </View>
          <Title text={ask().title} />
          <If when={draft().provenance}>{(note) => <Text class="text-[13px] text-warning">{note()}</Text>}</If>
          <If when={draft().to}>{(to) => <Text class="text-[13px] text-muted-foreground">{`To ${to()}`}</Text>}</If>
          <If when={draft().cc}>{(cc) => <Text class="text-[13px] text-muted-foreground">{`Cc ${cc()}`}</Text>}</If>
          <If when={draft().bcc}>
            {(bcc) => <Text class="text-[13px] text-muted-foreground">{`Bcc ${bcc()}`}</Text>}
          </If>
          <If when={draft().subject}>
            {(line) => <Text class="text-[13px] font-semibold text-foreground">{line()}</Text>}
          </If>
          <View class="rounded-(--radius) bg-background p-3">
            <Text class="select-text text-[13px] leading-5 text-foreground">{draft().body}</Text>
          </View>
          <If when={draft().files.length > 0}>
            <Text class="text-[13px] text-foreground">{`Attached: ${draft().files.join(", ")}`}</Text>
          </If>
          <If when={draft().alwaysNote}>{(note) => <Note text={note()} />}</If>
          <View class="flex-row flex-wrap justify-end gap-2">
            <CardButton
              label="Discard"
              fill="plain-destructive"
              enabled={idle() && !draft().retry}
              onPress={() => Cards.discardDraft(props.bot, ask().key)}
            />
            <If when={draft().canApproveAlways}>
              <CardButton label="Approve always" fill="plain" enabled={idle() && !draft().retry} onPress={approveAlways} />
            </If>
            <CardButton
              label={ask().busy ? "Saving…" : draft().canApprove ? draft().approveLabel : "Send"}
              fill="prominent"
              enabled={idle() && !draft().retry}
              onPress={send}
            />
          </View>
          <If when={!draft().canApprove}>
            <Text class="text-xs leading-[18px] text-muted-foreground">
              The bot has finished its turn, so Send asks it in the chat to send this draft as it is.
            </Text>
          </If>
          <Failure ask={ask()} />
          <If when={draft().retry}>
            <View class="flex-row justify-end">
              <Button
                label="Retry same action"
                size="sm"
                variant="ghost"
                disabled={!idle()}
                onPress={() => Cards.retryCard(props.bot, ask().key)}
              />
            </View>
          </If>
        </Frame>
      }
    >
      <Frame>
        <Eyebrow label="EDITING DRAFT" />
        <If when={draft().hasSubject}>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">Subject</Text>
            <Input
              value={subject()}
              onChange={({ value }) => subject.set(value)}
              accessibilityLabel="Subject"
              class="h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground"
            />
          </View>
        </If>
        <View class="gap-1">
          <Text class="text-xs text-muted-foreground">Message</Text>
          <Input
            multiline
            value={body()}
            onChange={({ value }) => body.set(value)}
            accessibilityLabel="Message"
            class="min-h-[120px] rounded-(--radius) border border-input bg-background p-2.5 text-[13px] leading-5 text-foreground"
          />
        </View>
        <View class="flex-row flex-wrap justify-end gap-2">
          <CardButton label="Cancel" fill="plain" enabled={idle()} onPress={cancel} />
          <CardButton label={ask().busy ? "Saving…" : "Save"} fill="prominent" enabled={idle() && !stale()} onPress={save} />
        </View>
        <Failure ask={ask()} />
        <If when={stale()}>
          <Text class="text-xs leading-[18px] text-destructive">
            This draft changed elsewhere. Your edits are still here. Load the latest draft before saving.
          </Text>
          <View class="flex-row justify-end">
            <Button label="Load latest draft" size="sm" variant="ghost" onPress={loadLatest} />
          </View>
        </If>
      </Frame>
    </If>
  );
}

/** A bot's request for credentials, as the GPUI card draws it: the Vault
 * description and website host to save it under, one masked field per
 * variable it named (a pasted multi-line value, such as a private key, is
 * kept hidden behind Replace), and Save and continue. Values never show
 * again; they leave the fields with the request. */
function SecretCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const secret = () => ask().secret!;
  const values = signal<Record<string, string>>({});
  // Multi-line values pasted whole, by variable: shown only as a count.
  const pasted = signal<Record<string, string>>({});
  const description = signal(untracked(secret).description);
  const website = signal(untracked(secret).website);
  const about = signal(false);
  const fields: Record<string, InputRef | undefined> = {};
  const idle = () => !ask().busy;
  const value = (name: string) => pasted()[name] ?? values()[name] ?? "";
  const clear = () => {
    values.set({});
    pasted.set({});
  };
  const decline = () => {
    clear();
    Cards.answerSecret(props.bot, ask().key, null);
  };
  const save = () => {
    const entered = secret().env.map((name) => ({ name, value: value(name) }));
    try {
      Cards.saveSecret(props.bot, ask().key, description(), website(), entered);
    } catch (error) {
      // Checked before anything was sent: the values stay to fix.
      alertProblem("Couldn't save it")(error);
      return;
    }
    // The values leave the fields with the request: a lost response never
    // leaves them on screen.
    clear();
  };
  const paste = (name: string, text: string) => {
    if (isMultiline(text)) {
      values.set({ ...values(), [name]: "" });
      pasted.set({ ...pasted(), [name]: text });
    } else {
      fields[name]?.insertText(text);
    }
  };
  const replace = (name: string) => {
    const { [name]: _, ...rest } = pasted();
    pasted.set(rest);
  };
  const field = "h-8 rounded-(--radius) border border-input bg-background px-2.5 text-[13px] text-foreground";
  return (
    <Frame>
      <Heading icon="lock" title={secret().heading} />
      <Text class="text-sm leading-5 text-foreground">{secret().reason}</Text>
      <View class="gap-2">
        <Input
          value={description()}
          onChange={({ value }) => description.set(value)}
          placeholder="Description, such as X, @username"
          accessibilityLabel="Vault description"
          disabled={!idle()}
          class={field}
        />
        <Input
          value={website()}
          onChange={({ value }) => website.set(value)}
          placeholder="Website host, such as x.com"
          accessibilityLabel="Website host"
          autoCapitalize="none"
          autoCorrect={false}
          disabled={!idle()}
          class={field}
        />
      </View>
      <View class="gap-3">
        {/* Kept by name: a new card state must not recreate a field being typed in. */}
        <Each of={secret().env}>
          {(name) => (
            <View class="gap-1.5">
              <Text class="font-mono text-xs text-muted-foreground">{name()}</Text>
              <If
                when={pasted()[name()]}
                else={
                  <Input
                    ref={(ref) => (fields[name()] = ref)}
                    masked
                    value={values()[name()] ?? ""}
                    onChange={({ value }) => values.set({ ...values(), [name()]: value })}
                    pasteBehavior="report"
                    onPaste={(e) => paste(name(), e.text)}
                    placeholder="Paste or type the value"
                    autoCapitalize="none"
                    autoCorrect={false}
                    accessibilityLabel={`${name()} value`}
                    disabled={!idle()}
                    class={field}
                  />
                }
              >
                {(text) => (
                  <View class="flex-row items-center gap-2">
                    <Text class="text-[13px] text-foreground">{pastedLabel(text())}</Text>
                    <Button label="Replace" size="sm" variant="ghost" disabled={!idle()} onPress={() => replace(name())} />
                  </View>
                )}
              </If>
            </View>
          )}
        </Each>
        <Note text="Values shorter than 4 bytes cannot be redacted from command or job output." />
      </View>
      <If when={about()}>
        <Note text={secret().about} />
      </If>
      <Failure ask={ask()} />
      <View class="gap-3 pt-1">
        <View class="flex-row flex-wrap items-center gap-x-1">
          <Note text="Encrypted on this server. Values stay out of chat." />
          <BaseButton
            onPress={() => about.set(!about())}
            accessibilityLabel={about() ? "Hide details about saving credentials" : "About saving credentials"}
            class="cursor-pointer"
          >
            <Text class="text-xs text-primary">{about() ? "Hide details" : "About saving"}</Text>
          </BaseButton>
        </View>
        <View class="flex-row flex-wrap justify-end gap-2">
          <CardButton label="Decline" fill="plain" enabled={idle()} onPress={decline} />
          <CardButton label={ask().busy ? "Saving…" : "Save and continue"} fill="prominent" enabled={idle()} onPress={save} />
        </View>
      </View>
    </Frame>
  );
}

/** Whether a paste holds a line break before its end: a value such as a
 * private key, kept whole and hidden. */
function isMultiline(text: string) {
  return /[\r\n]/.test(text.replace(/[\r\n]+$/, ""));
}

/** "Pasted 3 lines (1.2 kB…)": the count only, never the value. */
function pastedLabel(text: string) {
  let bytes = 0;
  for (const c of text) {
    const code = c.codePointAt(0)!;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  const lines = text.replace(/[\r\n]+$/, "").split(/\r\n|\r|\n/).length;
  return `Pasted ${lines} lines (${bytes} bytes), hidden.`;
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
      <Text class="select-text text-sm leading-5 text-foreground">{ask().title}</Text>
      <If when={notice().tried}>
        {(tried) => <Text class="text-[13px] leading-5 text-muted-foreground">{`Tried: ${tried()}`}</Text>}
      </If>
      <If
        when={replying()}
        else={
          <View class="flex-row flex-wrap justify-end gap-2">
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
                class="min-h-[60px] rounded-(--radius) border border-input bg-background p-2.5 text-[13px] leading-5 text-foreground"
              />
              <View class="flex-row flex-wrap justify-end gap-2">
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
              <Text class="rounded-(--radius) bg-background p-3 text-[13px] leading-5 text-foreground">{sent()}</Text>
              <CardButton label="Send again" fill="prominent" enabled={idle()} onPress={reply} />
            </View>
          )}
        </If>
      </If>
      <Failure ask={ask()} />
    </Frame>
  );
}

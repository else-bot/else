// The chat's composer: the text field, the files picked for the next message
// (uploaded as soon as they are picked), the message it replies to, bot
// mentions, Send and Stop. The message being sent, its files and the quote
// are Rust's (`Chats`); the text being typed is the field's.
import { computed, Image, keyboardFrame, safeArea, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, Input } from "nsh/base";
import { BotAvatar, type ChatState, Chats, type MentionOffer } from "else-native";
import arrowUp from "../../assets/arrow-up.svg";
import plus from "../../assets/plus.svg";
import stopIcon from "../../assets/stop.svg";
import xmark from "../../assets/xmark-circle-fill.svg";
import { Chip } from "./Files";

export function Composer(props: { bot: string; state: ChatState }) {
  const composer = () => props.state.composer;
  const draft = signal("");
  // The selection in the text (UTF-16 units) and whether the keyboard is
  // composing (marked text): a mention is offered only at a plain caret.
  const selection = signal({ start: 0, end: 0 });
  const composing = signal(false);
  // The field, whose caret a picked mention moves.
  let field: { setSelection(start: number, end?: number): void } | undefined;
  const height = signal(22);
  const empty = computed(() => draft().trim() === "" && composer().files.length === 0);
  const canSend = computed(() => !empty() && composer().uploaded && !composer().sending);
  // Stop shows only with a turn at work (not one parked on the owner, its
  // tasks or its jobs, which sending steers) and nothing typed.
  const showStop = computed(() => props.state.stop !== "hidden" && empty());
  const stopping = computed(() => props.state.stop === "stopping");

  const send = () => {
    if (!canSend()) return;
    const typed = draft().trim();
    Chats.send(props.bot, typed)
      .then((taken) => {
        // Only once the server took it, and only what was sent: a refused
        // or lost message keeps its words, and words typed meanwhile stay.
        if (taken && draft().trim() === typed) draft.set("");
      })
      .catch(() => {});
  };

  const attach = async () => {
    const { action } = await AlertDialog.show({
      presentation: "actionSheet",
      actions: [
        { id: "photos", label: "Photo Library" },
        { id: "files", label: "Choose File" },
        { id: "cancel", label: "Cancel", role: "cancel" },
      ],
    });
    if (action === "photos" || action === "files") await Chats.attach(props.bot, action).catch(() => {});
  };

  const offers = signal<MentionOffer[]>([]);
  // The bots offered for the mention typed at the caret, as the desktop's
  // picker offers them.
  const offer = () => {
    const { start, end } = selection();
    if (composing()) return offers.set([]);
    const text = draft();
    Chats.mentionOffers(text, start, end).then(
      // An answer about text or a caret the field moved on from, or that
      // came while the keyboard composes, is dropped.
      (offered) => {
        const now = selection();
        if (!composing() && draft() === text && now.start === start && now.end === end) offers.set(offered);
      },
      () => offers.set([]),
    );
  };
  const pick = async (bot: string) => {
    const { start, end } = selection();
    const text = draft();
    const picked = await Chats.pickMention(text, start, end, bot);
    // The field moved on and no longer offers that bot, or the owner typed,
    // moved the caret or started composing while the pick was worked out:
    // what they did since wins.
    const now = selection();
    if (!picked || draft() !== text || now.start !== start || now.end !== end || composing()) return;
    draft.set(picked.text);
    field?.setSelection(picked.caret, picked.caret);
    offers.set([]);
  };

  const notice = () =>
    composer().problem ?? composer().attachNotice ?? null;

  return (
    <View
      class="border-t-[0.5px] border-border bg-chat pt-2"
      style={{ paddingBottom: 8 + (keyboardFrame().height > 0 ? 0 : safeArea().bottom) }}
    >
      <If when={notice()}>
        {(message) => <Text class="px-4 pb-2 text-[13px] leading-[18px] text-destructive">{message()}</Text>}
      </If>
      <If when={composer().quoteTitle}>
        {(title) => (
          <View class="mx-3 mb-2 flex-row items-center gap-2 border-l-[3px] border-primary pl-3">
            <View class="flex-1 gap-0.5">
              <Text class="text-[13px] font-semibold text-primary">{title()}</Text>
              <Text class="line-clamp-2 text-[13px] leading-[18px] text-muted-foreground">
                {composer().quotePreview ?? ""}
              </Text>
            </View>
            <RemoveButton label="Cancel reply" onPress={() => Chats.replyTo(props.bot, null)} />
          </View>
        )}
      </If>
      <If when={offers().length > 0}>
        <View class="mx-3 mb-2 overflow-hidden rounded-xl border border-border bg-card">
          {offers().map((bot) => (
            <Button
              onPress={() => pick(bot.id)}
              accessibilityLabel={`Mention ${bot.name}`}
              class="flex-row items-center gap-3 px-4 py-2 active:bg-muted"
            >
              <BotAvatar shape={bot.avatarShape} color={bot.avatarColor} size={28} />
              <Text class="text-[17px] text-foreground">{bot.name}</Text>
            </Button>
          ))}
        </View>
      </If>
      <If when={composer().files.length > 0}>
        <View class="flex-row flex-wrap gap-2 px-3 pb-2">
          {composer().files.map((file) => (
            <View class="flex-row items-center">
              <Chip
                name={file.name}
                detail={file.detail}
                failed={file.failed}
                onPress={() => file.failed && Chats.retryUpload(props.bot, file.id)}
              />
              <RemoveButton label={`Remove ${file.name}`} onPress={() => Chats.removeFile(props.bot, file.id)} />
            </View>
          ))}
        </View>
      </If>
      <View class="flex-row items-end gap-2 px-3">
        <Button
          onPress={attach}
          accessibilityLabel="Attach"
          class="size-10 items-center justify-center rounded-full bg-muted active:opacity-60"
        >
          <Image src={plus} class="size-[18px]" style={{ tintColor: token("muted-foreground") }} />
        </Button>
        <View class="flex-1 flex-row items-end gap-2 rounded-[20px] border border-border py-1 pr-1 pl-3.5">
          <Input
            ref={(input) => (field = input)}
            multiline
            value={draft()}
            onChange={({ value }) => {
              draft.set(value);
              Chats.edited(props.bot);
              offer();
            }}
            onSelectionChange={(range) => {
              selection.set(range);
              offer();
            }}
            onCompositionChange={({ composing: now }) => composing.set(now)}
            onContentSizeChange={({ size }) => height.set(Math.min(Math.max(size.height, 22), 120))}
            placeholder="Message"
            accessibilityLabel="Message"
            class="flex-1 py-1 text-[17px] leading-[22px] text-foreground"
            style={{ height: height() + 8 }}
          />
          <If
            when={showStop()}
            else={
              <Button
                onPress={send}
                accessibilityLabel="Send message"
                class="size-8 items-center justify-center rounded-full bg-primary active:opacity-60"
                style={{ opacity: canSend() ? 1 : 0.35 }}
              >
                <Image src={arrowUp} class="size-4" style={{ tintColor: token("primary-foreground") }} />
              </Button>
            }
          >
            <Button
              onPress={() => Chats.stop(props.bot).catch(() => {})}
              disabled={stopping()}
              accessibilityLabel={stopping() ? "Stopping…" : "Stop"}
              class="size-8 items-center justify-center rounded-full bg-foreground active:opacity-60"
              style={{ opacity: stopping() ? 0.5 : 1 }}
            >
              <Image src={stopIcon} class="size-3" style={{ tintColor: token("chat") }} />
            </Button>
          </If>
        </View>
      </View>
    </View>
  );
}

/** A small remove button (SF's xmark.circle.fill), named by what it removes. */
export function RemoveButton(props: { label: string; onPress: () => void }) {
  return (
    <Button onPress={props.onPress} accessibilityLabel={props.label} class="p-2 active:opacity-50">
      <Image src={xmark} class="size-[18px]" style={{ tintColor: token("muted-foreground") }} />
    </Button>
  );
}

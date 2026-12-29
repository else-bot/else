// The composer: Enter sends, Shift+Enter starts a new line, Escape goes
// back to the sidebar. The files picked, pasted (a screenshot, files copied
// in the file manager) or dropped on it for the next message upload at
// once; the quotes stack above the field (the reply, the cited passages
// and what the owner says of each); typing @ offers bots to mention; Stop
// shows while the bot works and nothing is typed. The message being sent,
// its files and the quote are Rust's (`Chats`); the text is the field's.
import {
  cleanup,
  computed,
  type InputRef,
  keymap,
  Overlay,
  platform,
  Scroll,
  signal,
  Text,
  View,
  type ViewRef,
} from "nsh";
import { Desktop } from "else-native-desktop";
import { Button as BaseButton, Input } from "nsh/base";
import { BotAvatar, type ChatState, Chats, type MentionOffer, type QuoteItem } from "else-native";
import { bots } from "else-native/session";
import { keptDraft } from "../drafts";
import { focusComposer, focusSidebar, registerComposer } from "../store";
import { Button, IconButton } from "../ui/Button";
import { alertProblem } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { Chip } from "./Files";

export function Composer(props: { bot: string; state: ChatState }) {
  const composer = () => props.state.composer;
  const draft = keptDraft(props.bot);
  // The selection (UTF-16 units) and whether an input method composes: a
  // mention is offered only at a plain caret.
  const selection = signal({ start: 0, end: 0 });
  const composing = signal(false);
  const focused = signal(false);
  let field: InputRef | undefined;
  const height = signal(20);
  // A quote's comment can go without words of the composer's own.
  const empty = computed(
    () => draft().trim() === "" && composer().files.length === 0 && !composer().commented,
  );
  const canSend = computed(() => !empty() && composer().uploaded && !composer().sending);
  // Stop shows while a turn is at work, beside Send once there is
  // something to send (as the GPUI app has them); a turn that waits is
  // stopped from the menu.
  const stop = computed(() => props.state.stop);
  // GPUI names the field after the bot: "Message Ada".
  const botName = computed(() => bots().find((bot) => bot.id === props.bot)?.name ?? null);

  // As the GPUI app: the message leaves the field at once and shows in the
  // transcript, "Sending…", until the server confirms it (Rust's outbox).
  const send = () => {
    if (!canSend()) return;
    const typed = draft().trim();
    draft.set("");
    Chats.post(props.bot, typed).catch((error) => {
      // Nothing was sent: the words come back unless the owner typed anew.
      if (draft() === "") draft.set(typed);
      alertProblem("Couldn't send the message")(error);
    });
  };

  const offers = signal<MentionOffer[]>([]);
  // The offer Enter or Tab picks; the arrows move it, as in the GPUI app.
  const active = signal(0);
  const offer = () => {
    const { start, end } = selection();
    if (composing()) return offers.set([]);
    const text = draft();
    Chats.mentionOffers(text, start, end).then(
      (offered) => {
        const now = selection();
        if (!composing() && draft() === text && now.start === start && now.end === end) {
          offers.set(offered);
          active.set(0);
        }
      },
      () => offers.set([]),
    );
  };
  const pick = async (bot: string) => {
    const { start, end } = selection();
    const text = draft();
    const picked = await Chats.pickMention(text, start, end, bot);
    const now = selection();
    if (!picked || draft() !== text || now.start !== start || now.end !== end || composing()) return;
    draft.set(picked.text);
    field?.setSelection(picked.caret, picked.caret);
    offers.set([]);
    field?.focus();
  };

  // Pasted or dropped files join the message; pasted text goes in as typed.
  const attachFiles = (
    files: { file: File | null; name: string; type: string }[],
    uris: string[],
    tooLarge: { name: string }[],
  ) => {
    const failed = alertProblem("Couldn't attach the files");
    // Files copied in the file manager come as their paths, and may come
    // with their icons as pictures too: the paths win.
    if (uris.length > 0) {
      Chats.attachPaths(props.bot, uris).catch(failed);
      return;
    }
    // Wayland: a file manager's copied files (text/uri-list or GNOME's
    // list) come through the desktop crate.
    if (platform.os === "linux" && files.length === 0 && tooLarge.length === 0) {
      Desktop.copiedFiles()
        .then((copied) => (copied.length > 0 ? Chats.attachPaths(props.bot, copied) : undefined))
        .catch(failed);
      return;
    }
    for (const big of tooLarge) failed(new Error(`${big.name} is larger than 10 MB.`));
    for (const { file, name, type } of files) {
      if (!file) continue;
      file
        .arrayBuffer()
        .then((bytes) => Chats.attachData(props.bot, name, type, new Uint8Array(bytes)))
        .catch(failed);
    }
  };

  const notice = () => composer().problem ?? composer().attachNotice ?? null;
  cleanup(() => registerComposer(undefined));

  return (
    <View class="w-full items-center px-6 pb-3">
      <View class="w-full max-w-[760px] gap-2">
        <If when={notice()}>{(text) => <Text class="text-xs leading-4 text-destructive">{text()}</Text>}</If>
        <If when={offers().length > 0}>
          <View class="overflow-hidden rounded-(--radius-lg) border border-border bg-popover py-1 shadow-md">
            {offers().map((bot, index) => (
              <BaseButton
                onPress={() => pick(bot.id)}
                accessibilityLabel={`Mention ${bot.name}`}
                class={`cursor-pointer flex-row items-center gap-2 px-3 py-1.5 hover:bg-hover ${
                  index === active() ? "bg-selected" : ""
                }`}
              >
                <BotAvatar shape={bot.avatarShape} color={bot.avatarColor} size={20} />
                <Text class="text-[13px] text-popover-foreground">{bot.name}</Text>
              </BaseButton>
            ))}
          </View>
        </If>
        <View
          onFileDrop={(e) => {
            // Links dragged out of a web page go into the message as text,
            // at the caret; files join it.
            if (e.links.length > 0) {
              field?.insertText(e.links.join(" "));
              field?.focus();
            }
            if (e.uris.length === 0 && e.files.length === 0) return;
            attachFiles(
              e.files.filter((f) => f.status === "read"),
              e.uris,
              e.files.filter((f) => f.status === "tooLarge"),
            );
          }}
          // As the GPUI composer: no focus ring; in light a white field
          // on the page, in dark a hairline.
          class="gap-2 rounded-(--radius-lg) border border-border bg-popover px-3 py-2.5 shadow-sm dark:border-foreground/8 dark:bg-background"
        >
          <If when={composer().quotes.length > 0}>
            <QuoteStack bot={props.bot} quotes={composer().quotes} label={composer().quotesLabel} />
          </If>
          <If when={composer().files.length > 0}>
            <View class="flex-row flex-wrap gap-2">
              {composer().files.map((file) => (
                <View class="flex-row items-center gap-0.5">
                  <Chip
                    name={file.name}
                    detail={file.detail}
                    failed={file.failed}
                    onPress={() => file.failed && Chats.retryUpload(props.bot, file.id)}
                  />
                  <IconButton
                    icon="x"
                    size="sm"
                    label={`Remove ${file.name}`}
                    onPress={() => Chats.removeFile(props.bot, file.id)}
                  />
                </View>
              ))}
            </View>
          </If>
          <If when={composer().removed}>
            {(name) => (
              <View class="flex-row items-center gap-2">
                <Text class="line-clamp-1 shrink text-xs text-muted-foreground">{`Removed ${name()}`}</Text>
                <Button
                  label="Undo"
                  accessibilityLabel={`Put back ${name()}`}
                  size="sm"
                  variant="ghost"
                  onPress={() => Chats.undoRemove(props.bot).catch(() => {})}
                />
              </View>
            )}
          </If>
          <Input
            ref={(input: InputRef) => {
              field = input;
              registerComposer(input);
            }}
            testID="composer"
            multiline
            submitBehavior="submit"
            value={draft()}
            onChange={({ value }) => {
              draft.set(value);
              Chats.edited(props.bot);
              offer();
            }}
            onSubmit={send}
            pasteMaxSize={10 * 1024 * 1024}
            onPaste={(e) =>
              attachFiles(
                e.files.map((file) => ({ file, name: file.name, type: file.type })),
                e.uris,
                e.tooLarge,
              )
            }
            onSelectionChange={(range) => {
              selection.set(range);
              offer();
            }}
            onCompositionChange={({ composing: now }) => composing.set(now)}
            onContentSizeChange={({ size }) => height.set(Math.min(Math.max(size.height, 20), 200))}
            onFocus={() => focused.set(true)}
            onBlur={() => focused.set(false)}
            placeholder={botName() ? `Message ${botName()}…` : "Message…"}
            accessibilityLabel={botName() ? `Message ${botName()}` : "Message"}
            class="text-sm leading-5 text-foreground"
            style={{ height: height() }}
          />
          <If when={focused() && offers().length > 0}>
            <MentionKeys
              move={(by) => active.update((now) => (now + by + offers().length) % offers().length)}
              pick={() => {
                const bot = offers()[active()];
                if (bot) pick(bot.id);
              }}
              dismiss={() => offers.set([])}
              newline={() => field?.insertText("\n")}
            />
          </If>
          <If when={focused() && offers().length === 0}>
            <ComposerKeys newline={() => field?.insertText("\n")} />
          </If>
          <View class="flex-row items-center gap-1">
            <IconButton
              icon="paperclip"
              label="Attach files"
              onPress={() => Chats.attach(props.bot, "files").catch(alertProblem("Couldn't attach the files"))}
            />
            <View class="flex-1" />
            <If when={stop() !== "hidden"}>
              <BaseButton
                onPress={() => Chats.stop(props.bot).catch(alertProblem("Couldn't stop the work"))}
                disabled={stop() === "stopping"}
                accessibilityLabel={stop() === "stopping" ? "Stopping…" : "Stop work"}
                class="size-8 cursor-pointer items-center justify-center rounded-full bg-foreground hover:opacity-85 disabled:opacity-50"
              >
                <Icon name={stop() === "stopping" ? "loader-circle" : "square"} tone="background" size="xs" />
              </BaseButton>
            </If>
            <If when={stop() === "hidden" || !empty()}>
              <BaseButton
                onPress={send}
                disabled={!canSend()}
                accessibilityLabel="Send message"
                testID="send"
                class={`size-8 items-center justify-center rounded-full bg-primary disabled:opacity-35 ${
                  canSend() ? "cursor-pointer hover:bg-primary-hover" : ""
                }`}
              >
                <Icon name="arrow-up" tone="on-primary" size="md" />
              </BaseButton>
            </If>
          </View>
        </View>
        {/* The keys' hint shows only while it helps: focused and empty. Its
            line stays reserved so the composer never moves. */}
        <Text
          class={`-mt-0.5 px-[22px] text-[11.5px] leading-4 text-faint-foreground ${
            focused() && draft() === "" ? "" : "opacity-0"
          }`}
        >
          Enter to send · Shift+Enter for a new line
        </Text>
      </View>
    </View>
  );
}

/** The open mention offers' keys, before the field's: the arrows move
 * through them, Enter and Tab pick one, Escape closes them, and
 * Shift+Enter still starts a new line. */
function MentionKeys(props: {
  move: (by: number) => void;
  pick: () => void;
  dismiss: () => void;
  newline: () => void;
}) {
  keymap.bind("shift+enter", () => props.newline(), { when: "always", overFocused: true });
  keymap.bind("down", () => props.move(1), { when: "always", overFocused: true });
  keymap.bind("up", () => props.move(-1), { when: "always", overFocused: true });
  keymap.bind("enter", () => props.pick(), { when: "always", overFocused: true });
  keymap.bind("tab", () => props.pick(), { when: "always", overFocused: true });
  keymap.bind("escape", () => props.dismiss(), { when: "always", overFocused: true });
  return null;
}

/** The composer's own keys while it has the focus: Shift+Enter starts a new
 * line (Enter sends) and Escape goes back to the sidebar. */
function ComposerKeys(props: { newline: () => void }) {
  keymap.bind("shift+enter", () => props.newline(), { when: "always", overFocused: true });
  keymap.bind("escape", focusSidebar, { when: "always" });
  return null;
}

/** The quotes of the next message, stacked above the field as the GPUI
 * app has them: numbered over several, under "N quoted passages" and
 * Clear all; each folds to one line until "Show more", and a cited
 * passage's comment can be edited. */
function QuoteStack(props: { bot: string; quotes: QuoteItem[]; label?: string | null }) {
  const failed = alertProblem("Couldn't change the quote");
  return (
    <View class="gap-1">
      <If when={props.label}>
        {(label) => (
          <View class="flex-row items-center">
            <Text class="flex-1 text-xs text-muted-foreground">{label()}</Text>
            <Button
              label="Clear all"
              size="sm"
              variant="ghost"
              onPress={() => {
                Chats.clearQuotes(props.bot).catch(failed);
                focusComposer();
              }}
            />
          </View>
        )}
      </If>
      <Scroll class="max-h-[300px]" contentClass="gap-1">
        <Each of={props.quotes} key={(quote) => quote.id}>
          {(quote) => <QuoteCard bot={props.bot} quote={quote()} onFailed={failed} />}
        </Each>
      </Scroll>
    </View>
  );
}

function QuoteCard(props: { bot: string; quote: QuoteItem; onFailed: (error: unknown) => void }) {
  const quote = () => props.quote;
  const expanded = signal(false);
  const editing = signal(false);
  let card: ViewRef | undefined;
  return (
    <View
      ref={(view: ViewRef) => {
        card = view;
      }}
      class="flex-row items-start gap-2 rounded-(--radius) border-l-2 border-primary bg-muted py-1.5 pr-1 pl-2"
    >
      <If when={quote().number}>
        {(number) => (
          <View class="size-5 items-center justify-center rounded-full bg-primary/18">
            <Text class="text-xs font-semibold text-primary">{number()}</Text>
          </View>
        )}
      </If>
      <View class="flex-1 gap-0.5">
        <If
          when={expanded()}
          else={
            <View class="flex-row items-center gap-1.5">
              <Icon name="reply" tone="muted" size="xs" />
              <Text class="line-clamp-1 max-w-[40%] shrink-0 text-sm text-foreground">{quote().author}</Text>
              <Text class="text-sm text-muted-foreground">·</Text>
              <Text class="line-clamp-1 flex-1 text-sm text-muted-foreground">{quote().excerpt}</Text>
            </View>
          }
        >
          <Scroll class="max-h-[144px]">
            <Text class="select-text text-sm text-muted-foreground">{quote().text}</Text>
          </Scroll>
        </If>
        <If when={quote().comment !== ""}>
          <Text class={`text-sm text-foreground ${expanded() ? "" : "line-clamp-3"}`}>
            {expanded() ? quote().comment : quote().commentLine}
          </Text>
        </If>
        <If when={quote().long}>
          <View class="items-start">
            <Button
              label={expanded() ? "Show less" : "Show more"}
              size="sm"
              variant="ghost"
              onPress={() => expanded.update((now) => !now)}
            />
          </View>
        </If>
      </View>
      <View class="flex-row gap-0.5">
        <If when={quote().passage}>
          <IconButton icon="pencil" size="sm" label={quote().editLabel} onPress={() => editing.set(true)} />
        </If>
        <IconButton
          icon="x"
          size="sm"
          label="Remove quote"
          onPress={() => {
            Chats.removeQuote(props.bot, quote().id).catch(props.onFailed);
            focusComposer();
          }}
        />
      </View>
      <If when={editing() ? card : undefined}>
        {(anchor) => (
          <QuoteEditor
            anchor={anchor()}
            placement="top"
            text={quote().text}
            excerpt={quote().excerpt}
            comment={quote().comment}
            onSave={(comment) => {
              editing.set(false);
              Chats.commentQuote(props.bot, quote().id, comment).catch(props.onFailed);
              focusComposer();
            }}
            onCancel={() => {
              editing.set(false);
              focusComposer();
            }}
          />
        )}
      </If>
    </View>
  );
}

/** A box in the window: a selection's `pageBounds`. */
export type Bounds = { origin: { x: number; y: number }; size: { width: number; height: number } };

/** Past these, the editor's quote folds to three lines with "Show full quote". */
const LONG_QUOTE = 150;
const LONG_QUOTE_LINES = 3;

/** The comment being written for a quote, new (below the selection) or
 * already in the next message (above its card): Enter saves, Shift+Enter
 * starts a new line, Escape cancels. */
export function QuoteEditor(props: {
  anchor: ViewRef | Bounds;
  placement: "top" | "bottom";
  text: string;
  excerpt: string;
  comment: string;
  onSave: (comment: string) => void;
  onCancel: () => void;
}) {
  const comment = signal(props.comment);
  const full = signal(false);
  const focused = signal(false);
  let field: InputRef | undefined;
  const long = () => props.text.length > LONG_QUOTE || props.text.split("\n").length > LONG_QUOTE_LINES;
  const save = () => props.onSave(comment().trim());
  return (
    <Overlay
      anchor={props.anchor}
      placement={props.placement}
      align="start"
      offset={10}
      margin={8}
      onCancel={props.onCancel}
      class="w-[380px] gap-2 rounded-(--radius-lg) border border-border bg-popover p-2.5 shadow-lg"
    >
      <View class="border-l-2 border-primary/60 pl-2">
        <If
          when={full()}
          else={<Text class="line-clamp-3 text-sm text-muted-foreground">{props.excerpt}</Text>}
        >
          <Scroll class="max-h-[144px]">
            <Text class="select-text text-sm text-muted-foreground">{props.text}</Text>
          </Scroll>
        </If>
      </View>
      <If when={long()}>
        <View class="items-start">
          <Button
            label={full() ? "Collapse quote" : "Show full quote"}
            size="sm"
            variant="ghost"
            onPress={() => full.update((now) => !now)}
          />
        </View>
      </If>
      <View class="rounded-(--radius) border border-input bg-background px-2 py-1">
        <Input
          ref={(input: InputRef) => {
            field = input;
          }}
          autoFocus
          multiline
          submitBehavior="submit"
          value={comment()}
          onChange={({ value }) => comment.set(value)}
          onSubmit={save}
          onFocus={() => focused.set(true)}
          onBlur={() => focused.set(false)}
          placeholder="What should change here?"
          accessibilityLabel="Comment on the quote"
          class="min-h-[60px] text-sm leading-5 text-foreground"
        />
      </View>
      <If when={focused()}>
        <EditorKeys newline={() => field?.insertText("\n")} cancel={props.onCancel} />
      </If>
      <View class="flex-row justify-end gap-2">
        <Button label="Cancel" shortcut="escape" size="sm" variant="ghost" onPress={props.onCancel} />
        <Button label="Save" shortcut="enter" size="sm" variant="primary" onPress={save} />
      </View>
    </Overlay>
  );
}

/** The quote editor's keys while its field has the focus. */
function EditorKeys(props: { newline: () => void; cancel: () => void }) {
  keymap.bind("shift+enter", () => props.newline(), { when: "always", overFocused: true });
  keymap.bind("escape", () => props.cancel(), { when: "always", overFocused: true });
  return null;
}

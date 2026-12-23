// The emails that woke the bot, read in a dialog one at a time (Previous
// and Next step through a turn's emails): its headers, its HTML offline
// (or its text) and its files, each opened in its default app (`Mail`).
// Its links open in the browser or the mail client. A read that may pass
// offers Try again.
import { Scroll, signal, Text, View } from "nsh";
import { type EmailView, Mail, type MailItem } from "else-native";
import { message } from "else-native/scope";
import { Button } from "../ui/Button";
import { SafePage } from "./SafePage";
import { alertProblem, Dialog } from "../ui/Dialog";
import { Note, Problem } from "../ui/Text";

type Loaded =
  | { kind: "loading" }
  | { kind: "failed"; problem: string; retry: boolean }
  | { kind: "shown"; email: EmailView };

export function MailDialog(props: { mails: MailItem[]; start: number; onClose: () => void }) {
  const at = signal(Math.max(0, Math.min(props.start, props.mails.length - 1)));
  const mail = () => props.mails[at()];
  const loaded = signal<Loaded>({ kind: "loading" });
  const plain = signal(false);
  const load = (index: number) => {
    at.set(index);
    loaded.set({ kind: "loading" });
    Mail.open(props.mails[index].id).then(
      (read) => {
        if (at() !== index) return;
        if (read.email) loaded.set({ kind: "shown", email: read.email });
        else loaded.set({ kind: "failed", problem: read.problem ?? "", retry: read.retry });
      },
      (error) => at() === index && loaded.set({ kind: "failed", problem: message(error), retry: true }),
    );
  };
  load(at());
  const count = () => props.mails.length;
  return (
    <Dialog
      open
      wide
      onOpenChange={(open) => !open && props.onClose()}
      title={mail().title}
      footer={<Button label="Done" variant="primary" onPress={props.onClose} />}
    >
      <View class="gap-3">
        <If when={count() > 1}>
          <View class="flex-row items-center gap-1">
            <Button
              label="Previous"
              accessibilityLabel="Previous email"
              size="sm"
              variant="ghost"
              disabled={at() === 0}
              onPress={() => load(at() - 1)}
            />
            <Text class="text-xs text-muted-foreground">{`${at() + 1} of ${count()}`}</Text>
            <Button
              label="Next"
              accessibilityLabel="Next email"
              size="sm"
              variant="ghost"
              disabled={at() === count() - 1}
              onPress={() => load(at() + 1)}
            />
          </View>
        </If>
        {() => {
          const now = loaded();
          if (now.kind === "loading") return <Note text="Loading…" />;
          if (now.kind === "failed")
            return (
              <View class="items-start gap-2">
                {now.retry ? <Problem text={now.problem} /> : <Note text={now.problem} />}
                <If when={now.retry}>
                  <Button label="Try again" size="sm" onPress={() => load(at())} />
                </If>
              </View>
            );
          const email = now.email;
          return (
            <Scroll class="max-h-[420px]" contentClass="gap-3">
              <View class="gap-1">
                {email.headers.map((header) => (
                  <Text class="text-xs text-muted-foreground">
                    <Text class="font-semibold">{header.title}</Text> {header.value}
                  </Text>
                ))}
              </View>
              <If when={email.page}>
                <View class="flex-row gap-1">
                  <Button label="HTML" size="sm" variant={plain() ? "ghost" : "secondary"} onPress={() => plain.set(false)} />
                  <Button label="Plain text" size="sm" variant={plain() ? "secondary" : "ghost"} onPress={() => plain.set(true)} />
                </View>
              </If>
              <If when={email.htmlNote}>{(note) => <Note text={note()} />}</If>
              {() => {
                const page = email.page;
                if (page && !plain())
                  return (
                    <View class="gap-1">
                      <If when={page.blockedNote}>{(note) => <Note text={note()} />}</If>
                      <SafePage
                        page={page}
                        label={`The email ${mail().title}`}
                        class="h-[400px] overflow-hidden rounded-(--radius) border border-border"
                      />
                    </View>
                  );
                return (
                  <View class="gap-3">
                    <Text class="select-text text-[13px] leading-5 text-foreground">{email.text}</Text>
                    <If when={email.truncatedNote}>{(note) => <Note text={note()} />}</If>
                  </View>
                );
              }}
              {email.files.map((file, index) => (
                <Button
                  label={file.value}
                  icon="paperclip"
                  size="sm"
                  onPress={() =>
                    Mail.openAttachment(mail().id, email.parts[index], email.names[index]).catch(
                      alertProblem("Couldn't open the file"),
                    )
                  }
                />
              ))}
            </Scroll>
          );
        }}
      </View>
    </Dialog>
  );
}

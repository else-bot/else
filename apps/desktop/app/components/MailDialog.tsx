// An email that woke the bot, read in a dialog: its headers, its HTML
// offline (or its text) and its files, each opened in its default app
// (`Mail`). Its links open in the browser or the mail client.
import { Scroll, signal, Text, View } from "nsh";
import { type EmailView, Mail, type MailItem } from "else-native";
import { message } from "else-native/scope";
import { Button } from "../ui/Button";
import { SafePage } from "./SafePage";
import { alertProblem, Dialog } from "../ui/Dialog";
import { Note, Problem } from "../ui/Text";

type Loaded = { kind: "loading" } | { kind: "failed"; problem: string } | { kind: "shown"; email: EmailView };

export function MailDialog(props: { mail: MailItem; onClose: () => void }) {
  const loaded = signal<Loaded>({ kind: "loading" });
  const plain = signal(false);
  Mail.read(props.mail.id).then(
    (email) => loaded.set({ kind: "shown", email }),
    (error) => loaded.set({ kind: "failed", problem: message(error) }),
  );
  return (
    <Dialog
      open
      wide
      onOpenChange={(open) => !open && props.onClose()}
      title={props.mail.title}
      footer={<Button label="Done" variant="primary" onPress={props.onClose} />}
    >
      <View>
        {() => {
          const now = loaded();
          if (now.kind === "loading") return <Note text="Loading…" />;
          if (now.kind === "failed") return <Problem text={now.problem} />;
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
                        label={`The email ${props.mail.title}`}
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
                    Mail.openAttachment(props.mail.id, email.parts[index], email.names[index]).catch(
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

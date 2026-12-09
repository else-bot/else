// One email that woke a bot, as the inbox has it now: who sent it to whom,
// when, its text and its files. Rust fetches it (`else-native`'s `Mail`).
import { Scroll, signal, Text, View } from "nsh";
import { NavPage } from "nsh/base";
import { type EmailView, Mail } from "else-native";
import { Footnote, Group, LinkRow, Section, separated, ValueRow } from "../components/Grouped";

type Loaded = { kind: "loading" } | { kind: "failed"; message: string } | { kind: "shown"; email: EmailView };

export function Email(props: { mail: string; title: string }) {
  const loaded = signal<Loaded>({ kind: "loading" });
  Mail.read(props.mail).then(
    (email) => loaded.set({ kind: "shown", email }),
    (error) => loaded.set({ kind: "failed", message: error instanceof Error ? error.message : String(error) }),
  );
  return (
    <NavPage title={props.title} headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="gap-6 py-6">
          {() => {
            const now = loaded();
            if (now.kind === "loading") return <Footnote>Loading…</Footnote>;
            if (now.kind === "failed") return <Footnote>{now.message}</Footnote>;
            return <Shown mail={props.mail} email={now.email} />;
          }}
        </View>
      </Scroll>
    </NavPage>
  );
}

function Shown(props: { mail: string; email: EmailView }) {
  const email = props.email;
  // The attachment download under way, or why the last failed.
  const status = signal<{ running: boolean; line: string } | null>(null);
  const open = (index: number) => {
    if (status()?.running) return;
    const name = email.names[index];
    status.set({ running: true, line: `Downloading ${name}…` });
    Mail.openAttachment(props.mail, email.parts[index], name).then(
      () => status.set(null),
      (error) => status.set({ running: false, line: error instanceof Error ? error.message : String(error) }),
    );
  };
  return (
    <View class="gap-6">
      <Section>
        <View>{separated(email.headers.map((header) => <ValueRow title={header.title} value={header.value} />))}</View>
      </Section>
      <View>
        <Group class="p-4">
          <Text class="select-text text-[15px] leading-[21px] text-foreground">{email.text}</Text>
        </Group>
      </View>
      {email.truncatedNote ? <Footnote>{email.truncatedNote}</Footnote> : null}
      {email.files.length > 0 ? (
        <Section title="Attachments">
          <View>
            {separated(
              email.files.map((file, index) => (
                <LinkRow title={file.title} value={file.value} onPress={() => open(index)} />
              )),
            )}
          </View>
        </Section>
      ) : null}
      <If when={status()}>{(now) => <Footnote>{now().line}</Footnote>}</If>
    </View>
  );
}

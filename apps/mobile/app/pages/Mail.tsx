// One email that woke a bot, as the inbox has it now: who sent it to whom,
// when, its text and its files. Rust fetches it (`else-native`'s `Mail`).
import { Scroll, signal, Text, View } from "nsh";
import { NavPage } from "nsh/base";
import { type EmailView, Mail } from "else-native";
import { Footnote, Group, Section, ValueRow } from "../components/Grouped";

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
            return <Shown email={now.email} />;
          }}
        </View>
      </Scroll>
    </NavPage>
  );
}

function Shown(props: { email: EmailView }) {
  const email = props.email;
  return (
    <View class="gap-6">
      <Section rows={email.headers.map((header) => <ValueRow title={header.title} value={header.value} />)} />
      <View>
        <Group class="p-4">
          <Text class="select-text text-[15px] leading-[21px] text-foreground">{email.text}</Text>
        </Group>
      </View>
      {email.truncatedNote ? <Footnote>{email.truncatedNote}</Footnote> : null}
      {email.files.length > 0 ? (
        <Section
          title="Attachments"
          rows={email.files.map((file) => <ValueRow title={file.title} value={file.value} />)}
        />
      ) : null}
    </View>
  );
}

// A skill's files to review before installing it, as the server fetched
// them from the source: a list to open each one from, and each file's text.
import { Scroll, signal, Text, View } from "nsh";
import { Button, NavPage } from "nsh/base";
import { Cards, type SkillFileItem, type SkillFiles as Files } from "else-native";
import { Card, Chevron, Section, separated } from "../components/Grouped";
import { nav } from "../nav";
import { message } from "else-native/scope";

type Load = { kind: "loading" } | { kind: "failed"; message: string } | { kind: "loaded"; files: Files };

export function SkillFiles(props: { bot: string; askKey: string; title: string }) {
  const load = signal<Load>({ kind: "loading" });
  Cards.skillFiles(props.bot, props.askKey).then(
    (files) => load.set({ kind: "loaded", files }),
    (error) => load.set({ kind: "failed", message: message(error) }),
  );
  return (
    <NavPage title={props.title} headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <View class="py-6">
          {() => {
            const now = load();
            switch (now.kind) {
              case "loading":
                return (
                  <Card>
                    <Text class="p-4 text-muted-foreground">Loading files…</Text>
                  </Card>
                );
              case "failed":
                return (
                  <Card>
                    <Text class="p-4 text-destructive">{now.message}</Text>
                  </Card>
                );
              case "loaded":
                return (
                  <Section title="Files" footer={now.files.footer}>
                    <View>{separated(now.files.files.map((file) => <FileRow bot={props.bot} file={file} />))}</View>
                  </Section>
                );
            }
          }}
        </View>
      </Scroll>
    </NavPage>
  );
}

/** A file: its path and size, opening its text when the server sent it. */
function FileRow(props: { bot: string; file: SkillFileItem }) {
  const body = props.file.body;
  return (
    <Button
      onPress={() => {
        if (body != null) nav().push({ name: "skill-file", bot: props.bot, path: props.file.path, body });
      }}
      disabled={body == null}
      accessibilityLabel={`${props.file.path}, ${props.file.detail}`}
      class="min-h-11 flex-row items-center gap-3 px-4 py-[11px] active:bg-muted"
    >
      <Text class="line-clamp-1 text-[17px] text-foreground">{props.file.path}</Text>
      <Text class="line-clamp-1 flex-1 text-right text-[17px] text-muted-foreground">{props.file.detail}</Text>
      <If when={body != null}>
        <Chevron />
      </If>
    </Button>
  );
}

/** One file's text, selectable, in a monospaced face. */
export function SkillFile(props: { path: string; body: string }) {
  return (
    <NavPage title={props.path} headerLargeTitle={false}>
      <Scroll class="flex-1 bg-background">
        <Text class="select-text p-4 font-mono text-[13px] leading-[18px] text-foreground">{props.body}</Text>
      </Scroll>
    </NavPage>
  );
}

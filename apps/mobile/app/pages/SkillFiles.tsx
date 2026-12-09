// A skill's files to review before installing it, as the server fetched
// them from the source: a list to open each one from, and each file's text.
import { Image, Scroll, signal, Text, token, View } from "nsh";
import { Button, NavPage } from "nsh/base";
import { Cards, type SkillFileItem, type SkillFiles as Files } from "else-native";
import chevronRight from "../../assets/chevron-right.svg";
import { nav } from "../nav";

type Load = { kind: "loading" } | { kind: "failed"; message: string } | { kind: "loaded"; files: Files };

export function SkillFiles(props: { bot: string; askKey: string; title: string }) {
  const load = signal<Load>({ kind: "loading" });
  Cards.skillFiles(props.bot, props.askKey).then(
    (files) => load.set({ kind: "loaded", files }),
    (error) => load.set({ kind: "failed", message: error instanceof Error ? error.message : String(error) }),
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
                  <View class="mx-4 overflow-hidden rounded-[10px] bg-card">
                    <Text class="p-4 text-muted-foreground">Loading files…</Text>
                  </View>
                );
              case "failed":
                return (
                  <View class="mx-4 overflow-hidden rounded-[10px] bg-card">
                    <Text class="p-4 text-destructive">{now.message}</Text>
                  </View>
                );
              case "loaded":
                return (
                  <View>
                    <Text class="mx-4 px-4 pb-1.5 text-[13px] text-muted-foreground">FILES</Text>
                    <View class="mx-4 overflow-hidden rounded-[10px] bg-card">
                      {now.files.files.map((file, index) => (
                        <View>
                          <If when={index > 0}>
                            <View class="ml-4 h-[0.5px] bg-border" />
                          </If>
                          <FileRow bot={props.bot} file={file} />
                        </View>
                      ))}
                    </View>
                    <Text class="mx-4 px-4 pt-1.5 text-[13px] leading-[18px] text-muted-foreground">
                      {now.files.footer}
                    </Text>
                  </View>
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
        <Image src={chevronRight} class="size-[13px] opacity-60" style={{ tintColor: token("muted-foreground") }} />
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

// A skill's files to review before installing it, as the server fetched
// them from its source: each path with its size, and its text.
import { Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Cards, type SkillFileItem, type SkillFiles } from "else-native";
import { message } from "else-native/scope";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Note, Problem } from "../ui/Text";

type Loaded = { kind: "loading" } | { kind: "failed"; problem: string } | { kind: "shown"; files: SkillFiles };

export function SkillFilesDialog(props: { bot: string; askKey: string; title: string; onClose: () => void }) {
  const loaded = signal<Loaded>({ kind: "loading" });
  const open = signal<SkillFileItem | null>(null);
  Cards.skillFiles(props.bot, props.askKey).then(
    (files) => loaded.set({ kind: "shown", files }),
    (error) => loaded.set({ kind: "failed", problem: message(error) }),
  );
  return (
    <Dialog
      open
      wide
      onOpenChange={(now) => !now && props.onClose()}
      title={open()?.path ?? props.title}
      footer={
        <>
          <If when={open()}>
            <Button label="All Files" onPress={() => open.set(null)} />
          </If>
          <Button label="Done" variant="primary" onPress={props.onClose} />
        </>
      }
    >
      <View>
        {() => {
          const now = loaded();
          if (now.kind === "loading") return <Note text="Loading…" />;
          if (now.kind === "failed") return <Problem text={now.problem} />;
          const file = open();
          if (file) {
            return (
              <Scroll class="max-h-[420px] rounded-(--radius) bg-muted" contentClass="p-3">
                <Text class="select-text font-mono text-xs leading-[18px] text-foreground">
                  {file.body ?? "The server could not fetch this file."}
                </Text>
              </Scroll>
            );
          }
          return (
            <Scroll class="max-h-[420px]" contentClass="gap-1">
              {now.files.files.map((item) => (
                <BaseButton
                  onPress={() => open.set(item)}
                  accessibilityLabel={`${item.path}, ${item.detail}`}
                  class="cursor-pointer gap-0.5 rounded-(--radius) px-2 py-1.5 hover:bg-hover"
                >
                  <Text class="font-mono text-xs text-foreground">{item.path}</Text>
                  <Text class="text-[11px] text-muted-foreground">{item.detail}</Text>
                </BaseButton>
              ))}
              <Note text={now.files.footer} />
            </Scroll>
          );
        }}
      </View>
    </Dialog>
  );
}

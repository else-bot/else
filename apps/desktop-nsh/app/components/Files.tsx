// The files of a message: images as thumbnails, other files as chips. A
// press opens the file in its default app; its bytes are fetched once with
// the owner key (`Chats.localFile`).
import { Image, openUrl, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Chats, type FileItem } from "else-native";
import { alertProblem } from "../ui/Dialog";
import { Icon } from "../ui/Icon";

async function open(bot: string, file: FileItem) {
  try {
    const path = await Chats.localFile(bot, file.id);
    await openUrl(`file://${path}`);
  } catch (error) {
    alertProblem(`Couldn't open ${file.name}`)(error);
  }
}

export function Files(props: { bot: string; files: FileItem[]; trailing?: boolean }) {
  return (
    <View class={`flex-row flex-wrap gap-2 ${props.trailing ? "justify-end" : "justify-start"}`}>
      {props.files.map((file) =>
        file.image ? (
          <Thumbnail bot={props.bot} file={file} />
        ) : (
          <Chip name={file.name} detail={file.detail} onPress={() => open(props.bot, file)} />
        ),
      )}
    </View>
  );
}

function Thumbnail(props: { bot: string; file: FileItem }) {
  const path = signal<string | null>(null);
  Chats.localFile(props.bot, props.file.id).then(path.set, () => {});
  return (
    <BaseButton
      onPress={() => open(props.bot, props.file)}
      accessibilityLabel={props.file.name}
      class="size-[180px] cursor-pointer overflow-hidden rounded-(--radius-lg) bg-muted hover:opacity-90"
    >
      <If when={path()}>
        {(local) => <Image src={`file://${local()}`} class="size-full" style={{ objectFit: "cover" }} />}
      </If>
    </BaseButton>
  );
}

/** A file as a chip with its name and a detail line. */
export function Chip(props: { name: string; detail: string; failed?: boolean; onPress?: () => void }) {
  return (
    <BaseButton
      onPress={props.onPress}
      accessibilityLabel={`${props.name}, ${props.detail}`}
      class={`max-w-[260px] cursor-pointer flex-row items-center gap-2 rounded-(--radius) border bg-card px-2.5 py-1.5 hover:bg-hover ${
        props.failed ? "border-destructive" : "border-border"
      }`}
    >
      <Icon name="file-text" tone="muted" size="md" />
      <View class="shrink">
        <Text class="line-clamp-1 text-[13px] font-medium text-foreground">{props.name}</Text>
        <Text class={`text-[11px] ${props.failed ? "text-destructive" : "text-muted-foreground"}`}>{props.detail}</Text>
      </View>
    </BaseButton>
  );
}

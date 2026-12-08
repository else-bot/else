// The files of a message: photos as thumbnails, other files as chips. A tap
// opens the share sheet, where Quick Look, Files and other apps take it. A
// file's bytes are fetched once with the owner key (`Chats.localFile`).
import { Image, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { Chats, type FileItem } from "else-native";
import { Share } from "nsh-extra";

async function open(bot: string, file: FileItem) {
  try {
    const path = await Chats.localFile(bot, file.id);
    await Share.show({ files: [path] });
  } catch (error) {
    console.warn(`Couldn't open ${file.name}: ${String(error)}`);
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
    <Button
      onPress={() => open(props.bot, props.file)}
      accessibilityLabel={props.file.name}
      class="size-[180px] overflow-hidden rounded-[14px] bg-muted active:opacity-80"
    >
      <If when={path()}>{(local) => <Image src={`file://${local()}`} class="size-full" style={{ objectFit: "cover" }} />}</If>
    </Button>
  );
}

/** A file as a rounded chip with its name and a detail line. */
export function Chip(props: { name: string; detail: string; failed?: boolean; onPress?: () => void }) {
  return (
    <Button
      onPress={props.onPress}
      accessibilityLabel={`${props.name}, ${props.detail}`}
      class={`max-w-[260px] flex-row items-center gap-2 rounded-[14px] bg-muted px-3 py-2 active:opacity-70 ${
        props.failed ? "border border-destructive" : ""
      }`}
    >
      <Text class="text-[22px]">📄</Text>
      <View class="shrink">
        <Text class="line-clamp-1 text-[15px] font-medium text-foreground">{props.name}</Text>
        <Text class="text-xs text-muted-foreground">{props.detail}</Text>
      </View>
    </Button>
  );
}

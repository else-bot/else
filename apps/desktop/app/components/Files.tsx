// The files of a message: a bot's visuals drawn in place, images as
// thumbnails that open the image viewer, other files as chips. A press on
// a chip opens a document, picture or media file in its default app and
// saves anything else where the owner chooses; the secondary button offers
// both, and Copy image for a picture. Bytes are fetched once with the
// owner key (`Chats.localFile`).
import { computed, effect, Image, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { isAvailable, type MenuItem } from "nsh/desktop";
import { showMenu } from "../ui/ContextMenu";
import { ChatFiles, Chats, type FileItem, type Page, Pages } from "else-native";
import { message } from "else-native/scope";
import { alertProblem } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { copyImage, ImageViewer, saveFile } from "./ImageViewer";
import { pageTheme, SafePage } from "./SafePage";

/** A bot's HTML visual (`else_visual::MEDIA_TYPE`). */
const VISUAL = "application/vnd.else.visual+html";

function open(bot: string, file: FileItem) {
  if (!file.opens) return saveFile(bot, file);
  ChatFiles.open(bot, file.id).catch(alertProblem(`Couldn't open ${file.name}`));
}

/** A file's menu at the pointer. */
function fileMenu(bot: string, file: FileItem, at?: { x: number; y: number }) {
  if (!isAvailable) return;
  const items: (MenuItem | false)[] = [
    file.opens && { label: "Open", onSelect: () => open(bot, file) },
    { label: file.image ? "Save image to disk" : "Save to disk", onSelect: () => saveFile(bot, file) },
    file.image && { label: "Copy image to clipboard", onSelect: () => copyImage(bot, file) },
  ];
  showMenu(items, at);
}

export function Files(props: { bot: string; files: FileItem[]; trailing?: boolean }) {
  const images = computed(() => props.files.filter((file) => file.image));
  const viewing = signal<number | null>(null);
  return (
    <View class={`flex-row flex-wrap gap-2 ${props.trailing ? "justify-end" : "justify-start"}`}>
      {/* Rows kept by file: a streamed reply delivers new objects for the
          same files, which must not fetch a thumbnail or draw a visual again. */}
      <Each of={props.files} key={(file) => `${file.id}:${file.mediaType}:${file.image}`}>
        {(file) =>
          file().mediaType === VISUAL ? (
            <Visual bot={props.bot} file={file()} />
          ) : file().image ? (
            <Thumbnail
              bot={props.bot}
              file={file()}
              onPress={() => viewing.set(images().findIndex((image) => image.id === file().id))}
            />
          ) : (
            <View onContextMenu={(e) => fileMenu(props.bot, file(), e.pagePosition)}>
              <Chip name={file().name} detail={file().detail} onPress={() => open(props.bot, file())} />
            </View>
          )
        }
      </Each>
      <If when={viewing() !== null}>
        <ImageViewer bot={props.bot} images={images()} start={viewing() ?? 0} onClose={() => viewing.set(null)} />
      </If>
    </View>
  );
}

function Thumbnail(props: { bot: string; file: FileItem; onPress: () => void }) {
  const path = signal<string | null>(null);
  Chats.localFile(props.bot, props.file.id).then(path.set, () => {});
  return (
    <BaseButton
      onPress={props.onPress}
      onContextMenu={(e) => fileMenu(props.bot, props.file, e.pagePosition)}
      accessibilityLabel={`Open image ${props.file.name}`}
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

type Shown = { kind: "loading" } | { kind: "failed"; problem: string } | { kind: "shown"; page: Page };

/** A visual at the reading width in the app's theme, drawn again when the
 * theme changes; a press on one of its links opens it outside. */
function Visual(props: { bot: string; file: FileItem }) {
  const shown = signal<Shown>({ kind: "loading" });
  const theme = computed(() => pageTheme());
  // The file's id, not the file: each streamed update is a new object.
  const id = computed(() => props.file.id);
  effect(() => {
    const now = theme();
    Pages.visual(props.bot, id(), now).then(
      (page) => shown.set({ kind: "shown", page }),
      (error) => shown.set({ kind: "failed", problem: message(error) }),
    );
  });
  return (
    <View class="w-full">
      {() => {
        const now = shown();
        if (now.kind === "shown") return <SafePage page={now.page} label={props.file.name} fit class="w-full" />;
        return (
          <View class="h-24 w-full items-center justify-center rounded-(--radius-lg) bg-muted">
            <Text class="text-xs text-muted-foreground">
              {now.kind === "failed" ? `Couldn't show ${props.file.name}: ${now.problem}` : "Loading…"}
            </Text>
          </View>
        );
      }}
    </View>
  );
}

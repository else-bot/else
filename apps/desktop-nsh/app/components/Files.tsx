// The files of a message: a bot's visuals drawn in place, images as
// thumbnails, other files as chips. A press opens the file in its default
// app; its bytes are fetched once with the owner key (`Chats.localFile`).
import { computed, effect, Image, openUrl, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Chats, type FileItem, type Page, Pages } from "else-native";
import { message } from "else-native/scope";
import { alertProblem } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { pageTheme, SafePage } from "./SafePage";

/** A bot's HTML visual (`else_visual::MEDIA_TYPE`). */
const VISUAL = "application/vnd.else.visual+html";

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
        file.mediaType === VISUAL ? (
          <Visual bot={props.bot} file={file} />
        ) : file.image ? (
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

type Shown = { kind: "loading" } | { kind: "failed"; problem: string } | { kind: "shown"; page: Page };

/** A visual at the reading width in the app's theme, drawn again when the
 * theme changes; a press on one of its links opens it outside. */
function Visual(props: { bot: string; file: FileItem }) {
  const shown = signal<Shown>({ kind: "loading" });
  const theme = computed(() => pageTheme());
  effect(() => {
    const now = theme();
    Pages.visual(props.bot, props.file.id, now).then(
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

// A message's pictures over the whole window, one at a time: Esc closes,
// ← and → step through them, and Save image / Copy image act on the one
// shown. The words are the GPUI app's.
import { Image, platform, signal, Text, View } from "nsh";
import { Desktop } from "else-native-desktop";
import { Dialog } from "nsh/base";
import { ChatFiles, Chats, type FileItem } from "else-native";
import { Button, IconButton } from "../ui/Button";
import { alertProblem, useModal } from "../ui/Dialog";

/** Saves `file` where the owner chooses. */
export function saveFile(bot: string, file: FileItem) {
  ChatFiles.save(bot, file.id).catch(alertProblem(`Couldn't save ${file.name}`));
}

/** Puts the picture `file` on the clipboard. */
export function copyImage(bot: string, file: FileItem) {
  const failed = alertProblem("Couldn't copy the image");
  // Wayland: its own format and a PNG beside it, as the GPUI app copies.
  if (platform.os === "linux") {
    Chats.localFile(bot, file.id)
      .then((path) => Desktop.copyImageFile(path))
      .catch(failed);
    return;
  }
  ChatFiles.copyImage(bot, file.id, file.mediaType).catch(failed);
}

export function ImageViewer(props: { bot: string; images: FileItem[]; start: number; onClose: () => void }) {
  const at = signal(Math.max(0, Math.min(props.start, props.images.length - 1)));
  const path = signal<string | null>(null);
  const file = () => props.images[at()];
  const many = () => props.images.length > 1;
  const show = (index: number) => {
    if (index < 0 || index >= props.images.length) return;
    at.set(index);
    path.set(null);
    Chats.localFile(props.bot, props.images[index].id).then(
      (local) => at() === index && path.set(local),
      () => {},
    );
  };
  show(at());
  useModal(() => true);
  return (
    <Dialog
      open
      onOpenChange={(e) => !e.open && props.onClose()}
      accessibilityLabel="Image viewer"
      animation="fade"
      backdropClass="bg-scrim"
      class="m-0 size-full bg-transparent"
    >
      <View
        focusable
        onKeyDown={(e) => {
          if (e.key === "ArrowLeft") show(at() - 1);
          else if (e.key === "ArrowRight") show(at() + 1);
        }}
        class="flex-1 gap-3 p-4"
      >
        <View class="flex-row items-center gap-2">
          <Text class="line-clamp-1 flex-1 text-[13px] font-medium text-white">{file().name}</Text>
          <Button label="Save image" size="sm" onPress={() => saveFile(props.bot, file())} />
          <Button label="Copy image" size="sm" onPress={() => copyImage(props.bot, file())} />
          <Button
            label="Close"
            shortcut="escape"
            size="sm"
            accessibilityLabel="Close image viewer"
            onPress={props.onClose}
          />
        </View>
        <View class="flex-1 flex-row items-center gap-2">
          <If when={many()}>
            <IconButton icon="chevron-left" label="Previous image" disabled={at() === 0} onPress={() => show(at() - 1)} />
          </If>
          <View class="flex-1 self-stretch items-center justify-center">
            <If when={path()} else={<Text class="text-[13px] text-white">Loading…</Text>}>
              {(local) => (
                <Image
                  src={`file://${local()}`}
                  accessibilityLabel={file().name}
                  class="size-full"
                  style={{ objectFit: "contain" }}
                />
              )}
            </If>
          </View>
          <If when={many()}>
            <IconButton
              icon="chevron-right"
              label="Next image"
              disabled={at() === props.images.length - 1}
              onPress={() => show(at() + 1)}
            />
          </If>
        </View>
      </View>
    </Dialog>
  );
}

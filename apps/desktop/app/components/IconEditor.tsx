// Change icon…: a saved server's icon, as the GPUI app's editor offers it:
// generated letters (gradient or monogram, the letters and colour from the
// name unless chosen), a pattern, an emoji or a picture, each in one of the
// offered colours. The server keeps the choice for every desktop.
import { computed, Picker, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { type IconChoice, type IconFace, type ServerEntry, Servers } from "else-native";
import { Desktop } from "else-native-desktop";
import { servers } from "../servers";
import { Button } from "../ui/Button";
import { alertProblem, Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { SectionLabel } from "../ui/Text";
import { ServerIcon } from "./ServerIcon";

const KINDS: { kind: string; label: string }[] = [
  { kind: "default", label: "Default" },
  { kind: "letters", label: "Letters" },
  { kind: "pattern", label: "Pattern" },
  { kind: "emoji", label: "Emoji" },
  { kind: "picture", label: "Picture" },
];

const GENERATED: IconChoice = { kind: "default", style: null, letters: null, hue: null, emoji: null };

export function IconEditor(props: { server: string; onClose: () => void }) {
  const entry = computed<ServerEntry | undefined>(() => servers().find((s) => s.id === props.server));
  const start = entry()?.choice ?? GENERATED;
  const choice = signal<IconChoice>({ ...start });
  // A picture picked and not saved yet: it previews, and Save keeps it.
  const picture = signal<Uint8Array | null>(null);
  const problem = signal<string | null>(null);
  // A save on its way: a second press must not send another.
  const saving = signal(false);
  const hues = Servers.hues();
  const swatches: Record<number, string> = Object.fromEntries(hues.map((hue) => [hue, Servers.swatch(hue)]));
  const emoji = Servers.emoji();
  // What Save would show, drawn by Rust from the choice.
  const preview = computed<IconFace | null>(() => {
    const png = choice().kind === "picture" ? picture() : null;
    try {
      return Servers.preview(props.server, choice(), png);
    } catch {
      return entry()?.icon ?? null;
    }
  });

  const change = (patch: Partial<IconChoice>) => {
    problem.set(null);
    choice.set({ ...choice(), ...patch });
  };

  async function save() {
    if (saving()) return;
    saving.set(true);
    try {
      const png = choice().kind === "picture" ? picture() : null;
      if (png) await Servers.setPicture(props.server, png);
      else await Servers.setIcon(props.server, choice());
      props.onClose();
    } catch (error) {
      problem.set(error instanceof Error ? error.message : String(error));
    } finally {
      saving.set(false);
    }
  }

  async function pickPicture() {
    const [picked] = await Picker.pickFiles({
      filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "gif", "webp"] }],
      maxSize: Desktop.pictureLimit(),
    });
    if (!picked) return;
    if (picked.status === "tooLarge" || !picked.file) {
      problem.set(Desktop.pictureTooLarge());
      return;
    }
    try {
      const png = await Desktop.squarePicture(new Uint8Array(await picked.file.arrayBuffer()));
      picture.set(png);
      problem.set(null);
      choice.set({ ...choice(), kind: "picture" });
    } catch (error) {
      problem.set(error instanceof Error ? error.message : String(error));
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => open || props.onClose()}
      title="Change icon"
      description={entry() ? `How ${entry()!.name} shows in the rail, on every desktop.` : null}
      wide
      testID="icon-editor"
      footer={
        <>
          <Button
            label="Use generated icon"
            icon="undo"
            variant="ghost"
            onPress={() => {
              picture.set(null);
              problem.set(null);
              choice.set({ ...GENERATED });
            }}
          />
          <View class="flex-1" />
          <Button label="Cancel" variant="ghost" onPress={props.onClose} />
          <Button label="Save" variant="primary" disabled={saving()} onPress={save} testID="icon-save" />
        </>
      }
    >
      <View class="flex-row items-center gap-4">
        <If when={preview()}>{(face) => <ServerIcon face={face()} size={56} />}</If>
        <View class="flex-1 flex-row flex-wrap gap-1">
          {KINDS.map((item) => (
            <BaseButton
              onPress={() => (item.kind === "picture" ? pickPicture() : change({ kind: item.kind }))}
              accessibilityLabel={item.kind === "picture" ? "Choose a picture…" : item.label}
              accessibilityState={{ selected: choice().kind === item.kind }}
              class={`h-7 cursor-pointer justify-center rounded-(--radius) px-2.5 ${
                choice().kind === item.kind ? "bg-selected" : "hover:bg-hover"
              }`}
            >
              <Text class="text-[13px] text-foreground">{item.kind === "picture" ? "Picture…" : item.label}</Text>
            </BaseButton>
          ))}
        </View>
      </View>
      <If when={choice().kind === "picture"}>
        <Text class="text-xs text-muted-foreground">PNG, JPEG, GIF or WebP. Cropped to a square.</Text>
      </If>
      <If when={choice().kind === "letters"}>
        <View class="gap-3">
          <View class="flex-row gap-1">
            {["gradient", "monogram"].map((style) => (
              <BaseButton
                onPress={() => change({ style })}
                accessibilityLabel={style === "gradient" ? "Gradient" : "Monogram"}
                accessibilityState={{ selected: (choice().style ?? "gradient") === style }}
                class={`h-7 cursor-pointer justify-center rounded-(--radius) px-2.5 ${
                  (choice().style ?? "gradient") === style ? "bg-selected" : "hover:bg-hover"
                }`}
              >
                <Text class="text-[13px] text-foreground">{style === "gradient" ? "Gradient" : "Monogram"}</Text>
              </BaseButton>
            ))}
          </View>
          <Field
            label="Letters"
            value={choice().letters ?? ""}
            onChange={(letters) => change({ letters })}
            placeholder="From the name"
            help="One or two letters."
          />
        </View>
      </If>
      <If when={choice().kind === "emoji"}>
        <View class="flex-row flex-wrap gap-1">
          {emoji.map((item) => (
              <BaseButton
                onPress={() => change({ emoji: item })}
                accessibilityLabel={item}
                accessibilityState={{ selected: choice().emoji === item }}
                class={`size-8 cursor-pointer items-center justify-center rounded-(--radius) ${
                  choice().emoji === item ? "bg-selected" : "hover:bg-hover"
                }`}
              >
                <Text class="text-lg">{item}</Text>
              </BaseButton>
            ))}
        </View>
      </If>
      <If when={choice().kind === "letters" || choice().kind === "pattern" || choice().kind === "emoji"}>
        <View class="gap-2">
          <SectionLabel text="Colour" />
          <View class="flex-row flex-wrap gap-1.5">
            <BaseButton
              onPress={() => change({ hue: null })}
              accessibilityLabel="From the name"
              accessibilityState={{ selected: choice().hue === null }}
              class={`h-6 cursor-pointer justify-center rounded-full px-2 ${
                choice().hue === null ? "bg-selected" : "bg-secondary hover:bg-accent"
              }`}
            >
              <Text class="text-xs text-foreground">Auto</Text>
            </BaseButton>
            {hues.map((hue) => (
                <BaseButton
                  onPress={() => change({ hue })}
                  accessibilityLabel={`Hue ${hue}`}
                  accessibilityState={{ selected: choice().hue === hue }}
                  class={`size-6 cursor-pointer rounded-full ${choice().hue === hue ? "border-2 border-foreground" : ""}`}
                  style={{ backgroundColor: swatches[hue] }}
                />
              ))}
          </View>
        </View>
      </If>
      <If when={problem()}>{(text) => <Text class="text-xs text-destructive">{text()}</Text>}</If>
    </Dialog>
  );
}

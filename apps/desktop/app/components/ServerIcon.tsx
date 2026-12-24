// A saved server's icon as the GPUI rail draws it: letters on a gradient
// with a faint pattern from the name, a monogram, a pattern, an emoji, a
// picture, or a laptop for the server this computer's installation runs.
// Rust works out the colours (`IconFace`); this lays them out at a size.
import { Image, Text, View } from "nsh";
import type { IconFace } from "else-native";
import { Icon } from "../ui/Icon";

export function ServerIcon(props: { face: IconFace; size: number }) {
  const face = () => props.face;
  const radius = () => props.size * 0.275;
  const text = () => {
    const ratio = face().kind === "emoji" ? 0.52 : [...face().text].length > 1 ? 0.36 : 0.42;
    return props.size * ratio;
  };
  return (
    <View
      class="items-center justify-center overflow-hidden"
      style={{
        width: props.size,
        height: props.size,
        borderRadius: radius(),
        backgroundColor: face().background ?? undefined,
        backgroundImage: face().gradient ?? undefined,
        borderWidth: face().border ? props.size / 24 : 0,
        borderColor: face().border ?? undefined,
      }}
    >
      {() => {
        switch (face().kind) {
          case "device":
            return (
              <View class="size-full items-center justify-center bg-muted">
                <Icon name="laptop" tone="muted" size={props.size >= 36 ? "lg" : "md"} />
              </View>
            );
          case "picture":
            return (
              <Image
                src={picturePath(face().picture ?? "")}
                class="size-full"
                style={{ objectFit: "cover", borderRadius: radius() }}
              />
            );
          default:
            return (
              <>
                <If when={face().grid.length === 25}>
                  <Grid cells={face().grid} color={face().cell ?? "#ffffff1a"} inset={props.size * 0.1} />
                </If>
                <If when={face().text}>
                  <Text
                    class="font-semibold"
                    style={{ fontSize: text(), lineHeight: props.size, color: face().foreground ?? "#ffffff" }}
                  >
                    {face().text}
                  </Text>
                </If>
              </>
            );
        }
      }}
    </View>
  );
}

/** The 5×5 pattern, mirrored left to right, behind the letters. */
function Grid(props: { cells: boolean[]; color: string; inset: number }) {
  const rows = [0, 1, 2, 3, 4];
  return (
    <View class="absolute inset-0" style={{ padding: props.inset }}>
      {rows.map((row) => (
        <View class="flex-1 flex-row">
          {rows.map((col) => (
            <View class="flex-1" style={{ backgroundColor: props.cells[row * 5 + col] ? props.color : undefined }} />
          ))}
        </View>
      ))}
    </View>
  );
}

/** A saved picture's file, or a picked one's `data:` URI as it is. */
function picturePath(picture: string): string {
  return picture.startsWith("data:") ? picture : `file://${picture}`;
}

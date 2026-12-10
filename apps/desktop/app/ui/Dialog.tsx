// A titled dialog over the window, its actions in a footer: Cancel first,
// the primary action last. A neutral scrim dims the window behind it, as
// the GPUI app's does. Confirmations that cannot be undone use the
// platform's alert (`confirm`) instead.
import type { JSX } from "nsh";
import { cleanup, effect, keymap, signal, Text, untracked, View } from "nsh";
import { AlertDialog, Dialog as BaseDialog } from "nsh/base";
import { IconButton } from "./Button";
import { fieldFocused } from "./Field";

// How many of the app's dialogs show.
const openDialogs = signal(0);

/** A dialog shows over the window: the window's own Escape (closing Find)
 * stands down so the dialog's Escape closes it first. */
export const modalShown = () => openDialogs() > 0;

/** Counts a dialog toward `modalShown` while `open()` holds and its caller lives. */
export function useModal(open: () => boolean) {
  effect(() => {
    if (!open()) return;
    openDialogs.set(untracked(openDialogs) + 1);
    cleanup(() => openDialogs.set(untracked(openDialogs) - 1));
  });
}

export function Dialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string | null;
  children?: JSX.Element;
  footer: JSX.Element;
  wide?: boolean;
  /** The two-column dialogs (Create bot, New category), as wide as GPUI's. */
  large?: boolean;
  /** The rules dialog, wide enough to clear the sidebar and details. */
  xl?: boolean;
  /** A short picker (Move to Category), 380 wide as GPUI's. */
  narrow?: boolean;
  /** Near the top of the window, as GPUI places a dialog it does not centre. */
  top?: boolean;
  testID?: string;
  /** Closing asks first (unsaved edits): the platform alert it opens is
   * drawn under the dialog while a field in it holds the focus, so Escape
   * then only leaves the field, and the next Escape asks. */
  asks?: boolean;
}) {
  useModal(() => props.open);
  // Escape in a focused field only leaves the field in NSH; GPUI's dialogs
  // closed on that first Escape, so this one takes it while a field has the
  // focus. Elsewhere Escape goes to the dialog (and to an open list in it)
  // as usual.
  effect(() => {
    if (props.open && !props.asks && fieldFocused()) keymap.bind("escape", () => props.onOpenChange(false), { when: "always" });
  });
  return (
    <BaseDialog
      open={props.open}
      testID={props.testID}
      onOpenChange={(e) => props.onOpenChange(e.open)}
      accessibilityLabel={props.title}
      accessibilityDescription={props.description ?? undefined}
      animation="fade"
      backdropClass="bg-scrim"
      class={`max-w-full gap-4 rounded-(--radius-lg) border border-border bg-popover p-5 shadow-xl ${
        props.top ? "mx-auto mt-[68px] mb-auto" : "m-auto"
      } ${
        props.xl
          ? "w-[880px]"
          : props.large
            ? "w-[704px]"
            : props.wide
              ? "w-[520px]"
              : props.narrow
                ? "w-[380px]"
                : "w-[400px]"
      }`}
    >
      <View class="flex-row items-start gap-3">
        <View class="flex-1 gap-1">
          <Text role="header" class="text-lg font-semibold text-popover-foreground">
            {props.title}
          </Text>
          <If when={props.description}>
            {(text) => <Text class="text-sm text-muted-foreground">{text()}</Text>}
          </If>
        </View>
        <IconButton icon="x" label="Close" size="sm" onPress={() => props.onOpenChange(false)} />
      </View>
      {props.children}
      <View class="flex-row justify-end gap-2">{props.footer}</View>
    </BaseDialog>
  );
}

/** Asks the platform's alert whether to go ahead with `verb` (a destructive
 * action named by its verb); true when the user chose it. */
export async function confirm(title: string, description: string, verb: string): Promise<boolean> {
  const { action } = await AlertDialog.show({
    title,
    description,
    actions: [
      { id: "cancel", label: "Cancel", role: "cancel" },
      { id: "go", label: verb, role: "destructive" },
    ],
  });
  return action === "go";
}

/** Says in the platform's alert why `title` did not happen. */
export function alertProblem(title: string) {
  return (error: unknown) => {
    AlertDialog.show({
      title,
      description: error instanceof Error ? error.message : String(error),
      actions: [{ id: "ok", label: "OK", role: "cancel" }],
    });
  };
}

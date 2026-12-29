// The app's buttons, on `nsh/base`'s Button: compact pointer controls as
// the GPUI desktop draws them. Variants carry meaning (the primary action,
// a quiet one, one that cannot be undone); features never style buttons.
import { keymap, Text, View, type ViewRef } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Icon, type IconName, type IconTone } from "./Icon";
import { popupShadow } from "./popup";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "destructive" | "quiet-destructive";
export type ButtonSize = "sm" | "md";

const SURFACES: Record<ButtonVariant, string> = {
  primary: "bg-primary hover:bg-primary-hover active:opacity-90",
  secondary: "bg-secondary hover:bg-accent active:bg-selected",
  ghost: "hover:bg-hover active:bg-selected",
  destructive: "bg-destructive hover:opacity-90 active:opacity-80",
  "quiet-destructive": "bg-secondary hover:bg-accent active:bg-selected",
};

const LABELS: Record<ButtonVariant, string> = {
  primary: "text-primary-foreground",
  secondary: "text-foreground",
  ghost: "text-foreground",
  destructive: "text-destructive-foreground",
  "quiet-destructive": "text-destructive",
};

/** A shortcut beside the label: quiet, but legible on a filled button. */
const HINTS: Partial<Record<ButtonVariant, string>> = {
  primary: "text-primary-foreground opacity-75",
  destructive: "text-destructive-foreground opacity-75",
};

const ICON_TONES: Record<ButtonVariant, IconTone> = {
  primary: "on-primary",
  secondary: "foreground",
  ghost: "muted",
  destructive: "background",
  "quiet-destructive": "destructive",
};

const SIZE: Record<ButtonSize, string> = {
  sm: "h-7 px-2.5 gap-1.5",
  md: "h-8 px-3 gap-2",
};

export function Button(props: {
  label: string;
  onPress: () => void;
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: IconName;
  /** A keystroke (`"mod+shift+n"`) shown beside the label, as the platform writes it. */
  shortcut?: string;
  disabled?: boolean;
  /** Stretches to fill its row. */
  grow?: boolean;
  accessibilityLabel?: string;
  testID?: string;
}) {
  const variant = () => props.variant ?? "secondary";
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={props.disabled}
      accessibilityLabel={props.accessibilityLabel ?? props.label}
      testID={props.testID}
      class={`flex-row items-center justify-center rounded-(--radius) disabled:opacity-45 ${SIZE[props.size ?? "md"]} ${
        SURFACES[variant()]
      } ${props.disabled ? "" : "cursor-pointer"} ${props.grow ? "flex-1" : ""}`}
    >
      <If when={props.icon}>{(name) => <Icon name={name()} tone={ICON_TONES[variant()]} />}</If>
      <Text class={`text-[13px] font-medium ${LABELS[variant()]}`}>{props.label}</Text>
      <If when={props.shortcut}>{(keys) => <Shortcut keys={keys()} tone={HINTS[variant()]} />}</If>
    </BaseButton>
  );
}

/** A keystroke as the platform writes it (`⇧⌘N`), quiet, after a label. */
export function Shortcut(props: { keys: string; tone?: string }) {
  return <Text class={`text-[11px] ${props.tone ?? "text-faint-foreground"}`}>{label(props.keys)}</Text>;
}

/** `keystroke` as menus show it here. */
export function label(keystroke: string): string {
  try {
    return keymap.label(keystroke);
  } catch {
    return keystroke;
  }
}

/** An icon-only button: its name is for screen readers, and its tooltip
 * shows only what the icon does not say (its shortcut). */
export function IconButton(props: {
  icon: IconName;
  label: string;
  onPress: () => void;
  shortcut?: string;
  disabled?: boolean;
  selected?: boolean;
  tone?: IconTone;
  size?: "sm" | "md";
  testID?: string;
  /** Its view, for a menu it opens below it. */
  ref?: (node: ViewRef) => void;
}) {
  return (
    <BaseButton
      ref={props.ref}
      onPress={props.onPress}
      disabled={props.disabled}
      accessibilityLabel={props.label}
      accessibilityState={{ selected: props.selected }}
      testID={props.testID}
      tooltip={props.shortcut ? <Tip text={`${props.label}  ${label(props.shortcut)}`} /> : undefined}
      class={`items-center justify-center rounded-(--radius) hover:bg-hover active:bg-selected disabled:opacity-40 ${
        props.size === "sm" ? "size-6" : "size-7"
      } ${props.selected ? "bg-selected" : ""} ${props.disabled ? "" : "cursor-pointer"}`}
    >
      <Icon name={props.icon} tone={props.tone ?? "muted"} size={props.size === "sm" ? "xs" : "md"} />
    </BaseButton>
  );
}

function Tip(props: { text: string }) {
  return (
    <View class={`rounded-(--radius) border border-border bg-popover px-2 py-1 ${popupShadow("shadow-md")}`}>
      <Text class="text-xs text-popover-foreground">{props.text}</Text>
    </View>
  );
}

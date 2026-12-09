// Text roles the app repeats: a section's label, a quiet note, a problem.
import { Text } from "nsh";

/** A small, quiet label over a group ("Routines"), as the GPUI app's
 * `section_label`. */
export function SectionLabel(props: { text: string }) {
  return <Text class="text-xs font-medium text-muted-foreground/90">{props.text}</Text>;
}

/** A quiet line of explanation. */
export function Note(props: { text: string; center?: boolean }) {
  return (
    <Text class={`text-xs leading-[18px] text-muted-foreground ${props.center ? "text-center" : ""}`}>{props.text}</Text>
  );
}

/** Why something did not go through. */
export function Problem(props: { text: string }) {
  return <Text class="text-xs leading-[18px] text-destructive">{props.text}</Text>;
}

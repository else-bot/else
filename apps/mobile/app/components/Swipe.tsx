// Swipe gestures. Actions on a list row, as iOS lists have them (Mail,
// Messages): a drag sideways uncovers the actions on that side; letting go
// past half of them leaves them open, a long swipe runs the first one, and a
// tap on an action runs it. The drag follows the finger natively; the row
// springs to rest. Screen readers get the actions as the row's own
// (VoiceOver's Actions rotor), not as buttons hidden behind it. Where a row
// rests is Rust's (`Swipe.rest`).
import { createAnimatedValue, effect, Image, signal, Text, token, View, type JSX, type PanEvent } from "nsh";
import { Haptics } from "nsh/mobile";
import { Swipe } from "else-native";
import replyArrow from "../../assets/arrowshape-turn-up-left.svg";

/** One action behind the row. `id` says what it does, so a row shows
 * actions whose intent stays as shown. */
export type SwipeAction = { id: string; label: string; tint: string };

/** The width of each action. */
const WIDTH = 76;

// The Rust screens' `Spring::new(320.0)`: a mass of 1 that would swing once
// in 320 ms undamped, critically damped.
const OMEGA = (2 * Math.PI) / 0.32;
const SPRING = { stiffness: OMEGA * OMEGA, damping: 2 * OMEGA, mass: 1 };

/** Where the drag ended: the value the pan moved, or its translation. */
function endedAt(event: PanEvent): number {
  return event.value?.x ?? event.translation.x;
}

/**
 * `children` with `leading` actions behind its left edge and `trailing`
 * behind its right, the first of each the outermost. `onPress` is a tap on
 * the row while it rests closed; `label` is what screen readers say for it.
 * `onAction` runs an action by its id. A new `resetKey` (another item in a
 * reused cell, or actions that now say something else) closes the row.
 */
export function SwipeRow(props: {
  label: string;
  leading: SwipeAction[];
  trailing: SwipeAction[];
  onPress: () => void;
  onAction: (id: string) => void;
  resetKey: string;
  children: JSX.Element;
}) {
  const x = createAnimatedValue(0);
  const shown = signal<"closed" | "leading" | "trailing">("closed");
  const close = () => {
    shown.set("closed");
    x.spring(0, SPRING);
  };
  effect(() => {
    props.resetKey;
    shown.set("closed");
    x.set(0);
  });
  const ended = async (event: PanEvent) => {
    // A drag the system cancelled does nothing.
    if (event.cancelled) return close();
    const { leading, trailing, resetKey } = props;
    const to = await Swipe.rest(endedAt(event), leading.length, trailing.length);
    // The cell may show another row by now (a live update reordered the
    // list, or the row's actions changed): this swipe was not for it.
    if (props.resetKey !== resetKey) return;
    const target = to === "leading" ? leading.length * WIDTH : to === "trailing" ? -trailing.length * WIDTH : 0;
    shown.set(to === "leading" || to === "trailing" ? to : "closed");
    x.spring(target, SPRING);
    const run = to === "run-leading" ? leading[0] : to === "run-trailing" ? trailing[0] : undefined;
    if (run) {
      Haptics.impact("medium");
      props.onAction(run.id);
    }
  };
  const tap = () => (shown() === "closed" ? props.onPress() : close());
  const side = (actions: SwipeAction[], trailing: boolean) => (
    <View
      // Screen readers reach a side's buttons only while it is open.
      accessibilityElementsHidden={shown() !== (trailing ? "trailing" : "leading")}
      class={`absolute top-0 bottom-0 flex-row ${trailing ? "right-0" : "left-0"}`}
    >
      {/* The first action sits at the outer edge. */}
      {(trailing ? [...actions].reverse() : actions).map((action) => (
        <View
          role="button"
          accessibilityLabel={action.label}
          onPress={() => {
            close();
            props.onAction(action.id);
          }}
          class="w-[76px] items-center justify-center"
          style={{ backgroundColor: action.tint }}
        >
          <Text class="text-[15px] font-semibold text-white">{action.label}</Text>
        </View>
      ))}
    </View>
  );
  const all = () => [...props.leading, ...props.trailing];
  return (
    <View class="overflow-hidden">
      {() => side(props.leading, false)}
      {() => side(props.trailing, true)}
      <View
        pan={{ x }}
        onPanEnd={ended}
        onPress={tap}
        role="button"
        accessibilityLabel={props.label}
        accessibilityActions={all().map((action) => ({ name: action.id, label: action.label }))}
        onAccessibilityAction={({ actionName }) => props.onAction(actionName)}
        class="bg-chat"
        style={{ transform: [{ translateX: x }] }}
      >
        {props.children}
      </View>
    </View>
  );
}

/** How far a message is dragged for a reply. */
const REPLY_AT = 56;
/** The strip at the screen's left edge a reply drag leaves to the stack's
 * swipe back: a view over it, outside the dragged one, takes the touches
 * there. As wide as the chat's side margin, so it covers no text. */
const EDGE = 16;

/**
 * A message that a drag to the right quotes in a reply, as Messages does:
 * it follows the finger, slower past the point where letting go replies,
 * while the reply arrow fades in behind it. Leftward drags do nothing; the
 * message springs back either way.
 */
export function ToReply(props: { onReply: () => void; children: JSX.Element }) {
  const x = createAnimatedValue(0);
  const shown = x.interpolate({ inputRange: [0, REPLY_AT, 400], outputRange: [0, REPLY_AT, REPLY_AT + 50] });
  const arrow = x.interpolate({ inputRange: [0, REPLY_AT], outputRange: [0, 1] });
  return (
    <View>
      <View
        accessibilityElementsHidden
        class="absolute top-0 bottom-0 left-4 justify-center"
        style={{ opacity: arrow }}
      >
        <Image src={replyArrow} class="size-5" style={{ tintColor: token("muted-foreground") }} />
      </View>
      <View
        pan={{ x }}
        onPanEnd={(event) => {
          if (!event.cancelled && endedAt(event) >= REPLY_AT) {
            Haptics.impact("light");
            props.onReply();
          }
          x.spring(0, SPRING);
        }}
        style={{ transform: [{ translateX: shown }] }}
      >
        {props.children}
      </View>
      <View accessibilityElementsHidden class="absolute top-0 bottom-0 left-0" style={{ width: EDGE }} />
    </View>
  );
}

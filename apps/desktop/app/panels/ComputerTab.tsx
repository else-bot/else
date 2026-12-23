// The details panel's Computer tab: the bot's live screen (or why there is
// none), an upgrade or memory note with its button, and, expanded over the
// window, the screen the owner watches or takes over. While the owner
// controls it, the pointer, the wheel and every key (Tab and Shift+Tab
// too) go to the guest, and the host clipboard follows into it. The screen
// and its states are Rust's (`Computer`, `<ComputerScreen>`).
import {
  cleanup,
  Clipboard,
  effect,
  type KeyEvent,
  type Modifiers,
  platform,
  type Point,
  signal,
  Text,
  untracked,
  View,
  type ViewRef,
} from "nsh";
import { Dialog as BaseDialog } from "nsh/base";
import { BotAvatar, Computer, ComputerScreen, type ComputerView, type Handoff, type Keys } from "else-native";
import { bots } from "else-native/session";
import { useScope } from "else-native/scope";
import { handBack, setControlling, takeOverPending, tookOver, useHandoff } from "../computer";
import { Button } from "../ui/Button";
import { useModal } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { Segments } from "../ui/Segments";

const EMPTY: ComputerView = {
  screen: "loading",
  title: "Checking computer…",
  hint: "",
  error: null,
  expanded: false,
  mode: "watch",
  switching: false,
  controlling: false,
  locked: true,
  cursor: "default",
  modeNote: "Your input stays on this device",
  takeOverLabel: "Take over",
  notice: null,
  clickable: false,
  width: 0,
  height: 0,
  upgrade: null,
  memory: null,
};

const TONES: Record<string, string> = {
  muted: "text-muted-foreground",
  warning: "text-warning",
  danger: "text-destructive",
};

/** The Computer tab for `bot`, named and shaped as the bot list has it. */
export function ComputerPanel(props: { bot: string }) {
  const item = () => bots().find((bot) => bot.id === props.bot);
  return <ComputerTab bot={props.bot} name={item()?.name ?? ""} avatarShape={item()?.avatarShape ?? ""} />;
}

export function ComputerTab(props: { bot: string; name: string; avatarShape: string }) {
  const bot = props.bot;
  const scope = useScope(
    () => Computer.open(bot),
    (lease) => Computer.state(lease),
    (lease) => Computer.close(lease),
    EMPTY,
  );
  const state = (): ComputerView => {
    const why = scope.failed();
    return why === null ? scope.state() : { ...EMPTY, screen: "failed", title: why, error: why };
  };
  const handoff = useHandoff(bot);
  // A take-over asked from the bar or its shortcut, once the screen is open.
  effect(() => {
    if (takeOverPending() === bot && scope.handle() !== null) {
      tookOver();
      Computer.takeOver(bot).catch(() => {});
    }
  });
  const press = () => Computer.press(bot).catch(() => {});
  useModal(() => state().expanded);
  return (
    <View class="flex-1 gap-2 p-4" testID="computer-tab">
      <If
        when={state().screen === "live"}
        else={
          <BaseButtonArea clickable={state().clickable} onPress={press} class="min-h-[240px] flex-1 pb-16">
            <Placeholder state={state()} shape={props.avatarShape} />
          </BaseButtonArea>
        }
      >
        <BaseButtonArea
          clickable
          onPress={press}
          class="group h-[176px] overflow-hidden rounded-(--radius-lg) border border-border bg-secondary"
        >
          <ComputerScreen bot={bot} />
          <View class="absolute inset-0 items-center justify-center opacity-0 group-hover:opacity-100">
            <View class="flex-row items-center gap-2 rounded-full bg-scrim px-3 py-2">
              <Icon name="maximize-2" tone="background" size="sm" />
              <Text class="text-[13px] text-background">Open</Text>
            </View>
          </View>
        </BaseButtonArea>
      </If>
      <If when={state().upgrade}>
        {(note) => (
          <NoteBlock
            message={note().message}
            tone={note().tone}
            action={note().action ?? null}
            busy={note().busy}
            onPress={() => Computer.upgrade(bot).catch(() => {})}
          />
        )}
      </If>
      <If when={state().memory}>
        {(note) => (
          <NoteBlock
            message={note().message}
            tone={note().tone}
            action={note().action ?? null}
            busy={note().busy}
            onPress={() => Computer.resetMemory(bot).catch(() => {})}
          />
        )}
      </If>
      <If when={!state().expanded && state().error}>
        {(why) => <Text class="text-xs text-destructive">{why()}</Text>}
      </If>
      <BaseDialog
        open={state().expanded}
        animation="fade"
        accessibilityLabel={`${props.name}'s computer`}
        closeOnEscape={!state().controlling}
        closeOnBackdropPress={false}
        onOpenChange={(e) => {
          if (!e.open) Computer.collapse(bot).catch(() => {});
        }}
        backdropClass="bg-background"
        class="h-full w-full flex-row bg-background"
      >
        <Expanded bot={bot} name={props.name} state={state()} handoff={handoff()} shape={props.avatarShape} />
      </BaseDialog>
    </View>
  );
}

/** A view the screen's states press: a click wakes, retries or opens it. */
function BaseButtonArea(props: { clickable: boolean; onPress: () => void; class: string; children: unknown }) {
  return (
    <View
      class={`relative ${props.class} ${props.clickable ? "cursor-pointer" : ""}`}
      onPress={props.clickable ? props.onPress : undefined}
      role={props.clickable ? "button" : undefined}
    >
      {props.children as never}
    </View>
  );
}

/** The screen's state without a frame: the bot's shape in neutral grey,
 * absent rather than dimmed, and what to do. */
function Placeholder(props: { state: ComputerView; shape: string }) {
  return (
    <View class="flex-1 items-center justify-center gap-2">
      <View class="opacity-80">
        <BotAvatar shape={props.shape} color="gray" size={56} />
      </View>
      <Text class="pt-1 text-center text-sm font-medium text-foreground">{props.state.title}</Text>
      <Text class="text-center text-xs text-muted-foreground">{props.state.hint}</Text>
    </View>
  );
}

function NoteBlock(props: {
  message: string;
  tone: string;
  action: string | null;
  busy: boolean;
  onPress: () => void;
}) {
  return (
    <View class="gap-2">
      <Text class={`text-xs leading-[18px] ${TONES[props.tone] ?? "text-muted-foreground"}`}>{props.message}</Text>
      <If when={props.action}>
        {(label) => <Button label={label()} size="sm" grow disabled={props.busy} onPress={props.onPress} />}
      </If>
    </View>
  );
}

function keys(modifiers: Modifiers): Keys {
  return {
    control: modifiers.control,
    shift: modifiers.shift,
    alt: modifiers.alt,
    platform: modifiers.platform,
  };
}

/** The screen over the window: the guest's desktop, the Watching / Take
 * over switch, and, while the owner holds a bot's request, what it asked. */
function Expanded(props: { bot: string; name: string; state: ComputerView; handoff: Handoff | null; shape: string }) {
  const bot = props.bot;
  let screen: ViewRef | undefined;
  const size = { width: 0, height: 0 };
  const at = (point: Point) => ({ width: size.width, height: size.height, x: point.x, y: point.y });
  const mac = platform.os === "macos";
  const shareClipboard = () => {
    Clipboard.readText()
      .then((text) => Computer.shareClipboard(bot, text))
      .catch(() => {});
  };
  // Taking control gives the guest the host clipboard, and the keyboard.
  const controlling = signal(false);
  effect(() => {
    const now = props.state.controlling;
    if (now && !untracked(controlling)) {
      shareClipboard();
      screen?.focus();
    }
    controlling.set(now);
  });
  // The app's shortcuts stand down while the keys go to the computer.
  const focused = signal(false);
  effect(() => setControlling(props.state.controlling && focused()));
  cleanup(() => setControlling(false));
  const key = (e: KeyEvent, down: boolean) => {
    if (!props.state.controlling) return;
    const id = e.code !== "" ? e.code : e.key.toLowerCase();
    if (down && Computer.pastes(e.key, keys(e.modifiers))) {
      Clipboard.readText()
        .catch(() => "")
        .then((text) => Computer.paste(bot, id, e.key, keys(e.modifiers), text, mac));
      return;
    }
    Computer.key(bot, id, e.key, down, keys(e.modifiers));
  };
  return (
    <>
      <View class="min-w-0 flex-1">
        <View class="h-16 flex-row items-center justify-between px-6">
          <View>
            <Text class="text-[13px] font-medium text-foreground">{props.name}</Text>
            <Text class="text-xs text-muted-foreground">Computer</Text>
          </View>
          <Button
            label="Close"
            icon="minimize-2"
            variant="ghost"
            onPress={() => Computer.collapse(bot).catch(() => {})}
            testID="close-computer"
          />
        </View>
        <View
          ref={(ref: ViewRef) => {
            screen = ref;
          }}
          focusable
          accessibilityLabel={`${props.name}'s screen`}
          captureKeys={props.state.controlling ? "all" : "none"}
          onLayout={(e) => {
            size.width = e.bounds.size.width;
            size.height = e.bounds.size.height;
          }}
          onFocus={() => {
            focused.set(true);
            shareClipboard();
          }}
          onBlur={() => {
            focused.set(false);
            Computer.release(bot);
          }}
          onPress={props.state.clickable ? () => Computer.press(bot).catch(() => {}) : undefined}
          onMouseMove={(e) => {
            if (props.state.controlling) Computer.pointerMove(bot, at(e.position));
          }}
          onPressDown={(e) => {
            if (!props.state.controlling) return;
            screen?.focus();
            Computer.pointerButton(bot, "left", true, at(e.position), keys(e.modifiers));
          }}
          onMouseUp={(e) => {
            if (props.state.controlling) Computer.pointerButton(bot, e.button ?? "left", false, at(e.position), keys(e.modifiers));
          }}
          onContextMenu={(e) => {
            if (props.state.controlling) Computer.pointerButton(bot, "right", true, at(e.position), keys(e.modifiers));
          }}
          // NSH reports a middle button once it is released, as a click.
          onAuxClick={(e) => {
            if (!props.state.controlling || e.button !== "middle") return;
            const point = at(e.position);
            const held = keys(e.modifiers);
            Clipboard.readText()
              .catch(() => "")
              .then((text) => Computer.middleClick(bot, point, held, text));
          }}
          onWheel={(e) => {
            if (props.state.controlling) Computer.wheel(bot, at(e.position), e.delta.x, e.delta.y, e.deltaMode === "lines");
          }}
          onKeyDown={(e) => key(e, true)}
          onKeyUp={(e) => key(e, false)}
          // On a Mac typed text comes from the input method, composed (é, 漢),
          // and its keys do not reach `onKeyDown`, as in the GPUI app.
          onTextInput={mac && props.state.controlling ? (e) => Computer.typeText(bot, e.text) : undefined}
          style={{ cursor: props.state.clickable ? "pointer" : (props.state.cursor as never) }}
          class="relative mx-6 min-h-0 flex-1 overflow-hidden rounded-(--radius) bg-secondary"
          testID="computer-screen"
        >
          <If when={props.state.screen === "live"} else={<Placeholder state={props.state} shape={props.shape} />}>
            <ComputerScreen bot={bot} />
          </If>
        </View>
        <View class="h-20 flex-row items-center justify-center gap-3">
          <Segments
            label="Who controls the computer"
            value={props.state.mode}
            disabled={props.state.locked}
            onChange={(mode) => Computer.setMode(bot, mode).catch(() => {})}
            items={[
              { value: "watch", label: "Watching", icon: "eye", testID: "watch-computer" },
              { value: "control", label: props.state.takeOverLabel, testID: "control-computer" },
            ]}
          />
          <Text class="text-xs text-muted-foreground">{props.state.modeNote}</Text>
        </View>
        <If when={props.state.notice}>
          {(notice) => <Text class="px-6 pb-2 text-sm text-destructive">{notice()}</Text>}
        </If>
      </View>
      <If when={props.handoff?.taken ? props.handoff : null}>
        {(handoff) => (
          <View class="w-[280px] gap-3 border-l border-border bg-sidebar p-4" testID="handoff-panel">
            <View class="flex-row items-start gap-2">
              <View class="mt-0.5">
                <Icon name="laptop" tone="warning" size="sm" />
              </View>
              <Text class="min-w-0 flex-1 text-sm font-semibold text-foreground">{`${props.name} asked you to`}</Text>
            </View>
            <View class="border-l-2 border-warning/50 pl-2">
              <Text class="text-sm text-foreground">{handoff().reason}</Text>
            </View>
            <Text class="text-xs text-muted-foreground">
              {`You took over at ${handoff().since}. ${props.name} waits until you hand it back.`}
            </Text>
            <View class="flex-1" />
            <Button label="Hand back" variant="primary" size="sm" grow onPress={() => handBack(bot, handoff())} />
          </View>
        )}
      </If>
    </>
  );
}

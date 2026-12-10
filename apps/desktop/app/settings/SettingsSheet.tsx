// The Settings sheet over the window, as the GPUI app has it: one header
// (Settings over the server it edits, and Esc), the sections on the left
// under "This app" and "This server", and the section's pane, which
// scrolls in one padded column. Every section shares one size, so
// switching never resizes the sheet. Opened by Primary+, and else.bot ▸
// Settings…; a pane with unsaved edits asks before it is left.
import { keymap, Scroll, Text, untracked, View, windowSize } from "nsh";
import { Button as BaseButton, Dialog as BaseDialog } from "nsh/base";
import { activeServer } from "../servers";
import { Button } from "../ui/Button";
import { useModal } from "../ui/Dialog";
import { Icon } from "../ui/Icon";
import { type Section, SECTIONS } from "./sections";
import { closeSettings, selectSection, setDirty, settingsEmailBot, settingsOpen, settingsSection, settingsUsageBot } from "./sheet";

/** The sheet's size, shrunk only when the window cannot fit it with 32
 * points on every side. */
function size(): { width: number; height: number } {
  const room = windowSize();
  return {
    width: Math.max(0, Math.min(1120, room.width - 64)),
    height: Math.max(0, Math.min(900, room.height - 64)),
  };
}

/** The sheet. Primary+, is the application menu's Settings item. */
export function SettingsSheet() {
  useModal(settingsOpen);
  return (
    <BaseDialog
      open={settingsOpen()}
      onOpenChange={(e) => e.open || closeSettings()}
      accessibilityLabel="Settings"
      animation="fade"
      backdropClass="bg-transparent"
      closeOnEscape={false}
      class="m-auto overflow-hidden rounded-(--radius-lg) border border-border bg-popover shadow-xl"
      style={{ width: size().width, height: size().height }}
    >
      <If when={settingsOpen()}>
        <Body />
      </If>
    </BaseDialog>
  );
}

function Body() {
  keymap.bind("escape", () => closeSettings(), { when: "always" });
  return (
    <View class="flex-1" testID="settings-sheet">
      <View class="h-16 flex-row items-center gap-3 border-b border-border px-5">
        <View class="flex-1 gap-0.5">
          <Text role="header" class="text-[15px] font-semibold leading-5 text-popover-foreground">
            Settings
          </Text>
          <ServerIdentity />
        </View>
        <Button
          label="Esc"
          icon="x"
          size="sm"
          variant="ghost"
          accessibilityLabel="Close settings, Escape"
          onPress={() => closeSettings()}
        />
      </View>
      <View class="flex-1 flex-row">
        <View class="w-[170px] gap-1 border-r border-border bg-secondary/45 p-3">
          <Group title="This app" sections={SECTIONS.filter((s) => s.group === "app")} first />
          <Group title="This server" sections={SECTIONS.filter((s) => s.group === "server")} />
        </View>
        <View class="flex-1">
          {() => {
            const id = settingsSection();
            // The Email pane opens for its bot (`openEmailFor`): another
            // bot builds it again, once leaving it was allowed.
            if (id === "email") settingsEmailBot();
            // The Usage pane opened from a bot's details shows that bot.
            if (id === "usage") settingsUsageBot();
            const section = SECTIONS.find((s) => s.id === id) ?? SECTIONS[0];
            return untracked(() => {
              const Pane = section.pane;
              return (
                <Scroll class="flex-1" contentClass="min-h-full px-8 py-8" testID={`settings-${section.id}-content`}>
                  <Pane onClose={() => closeSettings(true)} onDirty={setDirty} />
                </Scroll>
              );
            });
          }}
        </View>
      </View>
    </View>
  );
}

function Group(props: { title: string; sections: Section[]; first?: boolean }) {
  return (
    <>
      <Text
        class={`px-2 pb-2 text-xs font-medium text-muted-foreground/90 ${props.first ? "pt-1" : "pt-6"} line-clamp-1`}
      >
        {props.title}
      </Text>
      {props.sections.map((section) => (
        <NavItem section={section} />
      ))}
    </>
  );
}

function NavItem(props: { section: Section }) {
  const chosen = () => settingsSection() === props.section.id;
  return (
    <BaseButton
      onPress={() => selectSection(props.section.id)}
      accessibilityLabel={props.section.title}
      accessibilityState={{ selected: chosen() }}
      testID={`settings-nav-${props.section.id}`}
      class={`h-8 cursor-pointer flex-row items-center gap-2 rounded-(--radius) px-2 ${
        chosen() ? "bg-selected" : "hover:bg-hover"
      }`}
    >
      <Icon name={props.section.icon} tone={chosen() ? "foreground" : "muted"} size="md" />
      <Text class={`text-sm ${chosen() ? "font-medium text-foreground" : "text-foreground"}`}>
        {props.section.title}
      </Text>
    </BaseButton>
  );
}

/** "Editing settings on" the server in use, its health dot and its
 * address, as the GPUI app's header has it. */
function ServerIdentity() {
  const dot = (health: string) =>
    health === "online"
      ? "bg-success"
      : health === "unauthorized" || health === "incompatible"
        ? "bg-warning"
        : health === "offline"
          ? "bg-destructive"
          : "bg-muted-foreground";
  return (
    <If when={activeServer()}>
      {(server) => (
        <View
          class="flex-row items-center gap-1.5"
          accessibilityLabel={`Editing settings on ${server().name}. ${server().origin}. ${server().status}`}
        >
          <Text class="text-xs leading-4 text-muted-foreground">Editing settings on</Text>
          <Text class="max-w-[220px] text-xs leading-4 font-medium text-foreground line-clamp-1">{server().name}</Text>
          <View class={`size-1.5 rounded-full ${dot(server().health)}`} />
          <Text class="min-w-0 flex-1 pl-1 text-xs leading-4 text-foreground/60 line-clamp-1">{server().origin}</Text>
        </View>
      )}
    </If>
  );
}

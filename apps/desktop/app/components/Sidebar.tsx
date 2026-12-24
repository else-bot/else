// The sidebar: the brand and New Bot, the bot list in its sections (the
// main bot, those waiting on the owner, then each category; a category
// folds away), and New Category. Rows select a bot; the secondary button
// opens a bot's menu. With the focus in the list, ↑ and ↓ (Ctrl+P and
// Ctrl+N) move the selection and Enter goes to the composer. As in the
// GPUI sidebar, a bot drags onto a category (its header or a bot in it) to
// move there, and a category's header drags onto another to reorder them.
import { type JSX, keymap, List, signal, Text, untracked, View, type ViewRef } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { isAvailable, type MenuItem } from "nsh/desktop";
import { showMenu } from "../ui/ContextMenu";
import { type BotItem, type BotLine, BotAvatar, Categories, type Face, type SectionItem, Session } from "else-native";
import { link, sidebar as botList } from "else-native/session";
import { IconButton, label as shortcutLabel } from "../ui/Button";
import { openSettings } from "../settings/sheet";
import { alertProblem, confirm } from "../ui/Dialog";
import { Icon, type IconName, type IconTone } from "../ui/Icon";
import { pointerOff, pointerOn } from "./warm";
import {
  deleteBot,
  editBot,
  focusComposer,
  moveSelection,
  newBot,
  newCategory,
  openBot,
  openDialog,
  registerSidebar,
  selected,
} from "../store";

export function Sidebar() {
  const focused = signal(false);
  return (
    <View class="flex-1 bg-sidebar">
      <View class="h-13 flex-row items-center gap-1 pr-2 pl-4">
        <View class="flex-1 flex-row items-baseline">
          <Text class="text-xl font-bold text-sidebar-foreground">else</Text>
          <Text class="text-xl font-bold text-primary">.</Text>
        </View>
        <IconButton icon="square-pen" label="New bot" shortcut="mod+shift+n" onPress={newBot} testID="new-bot" />
      </View>
      <ConnectionNote />
      <View
        ref={(view: ViewRef) => registerSidebar(view)}
        focusable
        onFocusIn={() => focused.set(true)}
        onFocusOut={() => focused.set(false)}
        accessibilityLabel="Bots"
        class="flex-1"
      >
        <If when={focused()}>
          <ListKeys />
        </If>
        <List
          each={botList().lines}
          keyExtractor={(line) => line.key}
          estimatedItemSize={44}
          class="flex-1"
          contentClass="px-2 pb-2"
          empty={<Placeholder />}
        >
          {(line) => <Line line={line()} />}
        </List>
      </View>
      <View class="flex-row items-center gap-1 border-t border-sidebar-border px-2 py-2">
        <SettingsButton />
        <IconButton icon="folder-plus" label="New category" shortcut="mod+shift+g" onPress={newCategory} />
      </View>
    </View>
  );
}

/** Settings with its key, as the GPUI sidebar's footer has it. */
function SettingsButton() {
  return (
    <BaseButton
      onPress={() => openSettings()}
      disabled={link().session === 0}
      accessibilityLabel="Settings"
      testID="sidebar-settings"
      class="h-7 min-w-0 flex-1 cursor-pointer flex-row items-center gap-1.5 rounded-(--radius) px-2 hover:bg-hover active:bg-selected disabled:opacity-45"
    >
      <Icon name="settings" tone="muted" />
      <Text class="flex-1 text-[13px] text-sidebar-foreground">Settings</Text>
      <View class="rounded-sm bg-foreground/7 px-1.5 py-px">
        <Text class="text-[11.5px] text-muted-foreground">{shortcutLabel("mod+,")}</Text>
      </View>
    </BaseButton>
  );
}

/** The list's keys, bound while the focus is in it. */
function ListKeys() {
  keymap.bind({
    down: () => moveSelection(1),
    up: () => moveSelection(-1),
    "ctrl+n": () => moveSelection(1),
    "ctrl+p": () => moveSelection(-1),
    enter: focusComposer,
  });
  return null;
}

function Line(props: { line: BotLine }) {
  return (
    <DropZone line={props.line}>
      <If
        when={props.line.header}
        else={
          <If when={props.line.bot} else={<NoBots />}>
            <DraggableBot line={props.line} />
          </If>
        }
      >
        {(header) => (
          <DraggableCategory category={header().collapsible ? header().section : ""} title={header().title}>
            <HeaderButton header={header()} line={props.line} />
          </DraggableCategory>
        )}
      </If>
    </DropZone>
  );
}

/** An open category without bots, as the GPUI sidebar says it. */
function NoBots() {
  return (
    <View class="px-2 py-1">
      <Text class="text-xs text-muted-foreground">No bots</Text>
    </View>
  );
}

/** What a sidebar drag carries; the rail's servers drag in the same
 * window, as `{ kind: "server" }`. */
type Dragged = { kind: "bot" | "category"; id: string };

const isDragged = (value: unknown): value is Dragged => {
  const kind = (value as Dragged | null)?.kind;
  return kind === "bot" || kind === "category";
};

/** The category a bot is listed in ("" for Unassigned), if it is in one. */
function categoryOf(bot: string): string | null {
  return untracked(botList).lines.find((line) => line.bot?.id === bot && line.dropCategory != null)?.dropCategory ?? null;
}

/** The categories in the owner's order. */
function categoryOrder(): string[] {
  return untracked(botList)
    .lines.filter((line) => line.header && line.dropCategory)
    .map((line) => line.dropCategory!);
}

/** Where a drag over `line` lands: into its category (a bot), or before
 * or after its category (a category's header). */
type Landing = "into" | "before" | "after";

/** A line a drag can land on: a category's header or a bot in it. */
function DropZone(props: { line: BotLine; children: JSX.Element }) {
  const landing = signal<Landing | null>(null);
  const target = () => props.line.dropCategory;
  const takes = (value: unknown) => {
    if (!isDragged(value)) return false;
    const dragged = value;
    const category = target();
    if (category == null) return false;
    if (dragged.kind === "bot") return categoryOf(dragged.id) !== category;
    // Categories reorder on their headers; Unassigned stays last.
    return props.line.header != null && category !== "" && dragged.id !== category;
  };
  const enter = (value: unknown) => {
    const dragged = value as Dragged;
    if (dragged.kind === "bot") return landing.set("into");
    const order = categoryOrder();
    // From above it lands below the target, from below above it, as GPUI's.
    landing.set(order.indexOf(dragged.id) < order.indexOf(target()!) ? "after" : "before");
  };
  const drop = (value: unknown) => {
    landing.set(null);
    // A reused cell may hold another line than when the drag asked it.
    if (!takes(value)) return;
    const dragged = value as Dragged;
    const category = target()!;
    if (dragged.kind === "bot") moveBotTo(dragged.id, category);
    else moveCategoryOnto(dragged.id, category);
  };
  return (
    <If when={target() != null} else={props.children}>
      <View
        canDrop={takes}
        onDragEnter={({ value }) => enter(value)}
        onDragLeave={() => landing.set(null)}
        onDrop={({ value }) => drop(value)}
        class={`rounded-(--radius) ${landing() === "into" ? "bg-primary/15" : ""}`}
      >
        {props.children}
        <If when={landing() === "before" || landing() === "after"}>
          <View class={`absolute inset-x-1 h-0.5 rounded-full bg-primary ${landing() === "before" ? "top-2" : "bottom-0"}`} />
        </If>
      </View>
    </If>
  );
}

/** A bot's row, which drags onto a category while the list has them. */
function DraggableBot(props: { line: BotLine }) {
  const bot = () => props.line.bot!;
  const draggable = () => !bot().main && !bot().deleting && botList().lines.some((line) => line.header?.collapsible);
  return (
    <View
      dragValue={draggable() ? ({ kind: "bot", id: bot().id } satisfies Dragged) : undefined}
      dragPreview={<DragPill text={bot().name} />}
      class="data-dragging:opacity-40"
    >
      <BotRow bot={bot()} />
    </View>
  );
}

/** A category's header, which drags onto another to reorder them. */
function DraggableCategory(props: { category: string; title: string; children: JSX.Element }) {
  return (
    <View
      dragValue={props.category ? ({ kind: "category", id: props.category } satisfies Dragged) : undefined}
      dragPreview={<DragPill text={props.title} />}
      class="data-dragging:opacity-40"
    >
      {props.children}
    </View>
  );
}

/** What follows the pointer while a bot or a category is dragged. */
function DragPill(props: { text: string }) {
  return (
    <View class="rounded-(--radius) border border-border bg-popover px-3 py-1.5 shadow-md">
      <Text class="text-[13px] font-medium text-popover-foreground">{props.text}</Text>
    </View>
  );
}

/** Moves `bot` into `category` ("" or null for Unassigned); a refusal says why. */
function moveBotTo(bot: string, category: string | null) {
  Categories.moveBotTo(bot, category || null).catch(alertProblem("Couldn't move the bot"));
}

/** Moves category `dragged` into `target`'s place; a refusal says why. */
function moveCategoryOnto(dragged: string, target: string) {
  Categories.moveCategoryOnto(dragged, target).catch(alertProblem("Couldn't move the category"));
}

function HeaderButton(props: { header: SectionItem; line: BotLine }) {
  const header = () => props.header;
  return (
    <BaseButton
      onPress={() => header().collapsible && Session.toggleSection(header().section)}
      onContextMenu={(e) => header().section && openCategoryMenu(header().section, e.pagePosition)}
      accessibilityLabel={`${header().title}, ${header().count}`}
      accessibilityState={{ expanded: header().collapsible ? !header().collapsed : undefined }}
      class={`mt-3 h-7 flex-row items-center gap-1 rounded-(--radius) px-2 ${
        header().collapsible ? "cursor-pointer hover:bg-hover" : ""
      }`}
    >
      <Text class="flex-1 text-xs font-semibold text-muted-foreground">
        {header().title}
      </Text>
      <If
        when={header().collapsible}
        else={
          <View class="h-[18px] min-w-[18px] items-center justify-center rounded-full bg-secondary px-1.5">
            <Text class="text-[11px] font-medium text-muted-foreground">{header().count}</Text>
          </View>
        }
      >
        <Icon name={header().collapsed ? "chevron-right" : "chevron-down"} tone="muted" size="xs" />
      </If>
    </BaseButton>
  );
}

function BotRow(props: { bot: BotItem }) {
  const bot = () => props.bot;
  const isSelected = () => selected() === bot().id;
  // A bot being deleted stays, dimmed, and takes no clicks or menu.
  const dimmed = () => bot().deleting || (bot().muted && !bot().needsYou && !isSelected());
  return (
    <BaseButton
      onPress={() => openBot(bot().id)}
      onContextMenu={(e) => openBotMenu(bot(), e.pagePosition)}
      onMouseEnter={() => pointerOn(bot().id)}
      onMouseLeave={pointerOff}
      disabled={bot().deleting}
      accessibilityLabel={`${bot().name}, ${bot().statusText}`}
      accessibilityState={{ selected: isSelected() }}
      testID={`bot-${bot().id}`}
      class={`min-h-[42px] flex-row items-center gap-2.5 rounded-(--radius) px-2 py-[3px] ${
        isSelected() ? "bg-selected" : bot().deleting ? "" : "hover:bg-hover"
      } ${bot().deleting ? "" : "cursor-pointer"} ${dimmed() ? "opacity-50" : ""}`}
    >
      <View class="size-[30px] items-center justify-center">
        <BotAvatar
          shape={bot().avatarShape}
          color={bot().avatarColor}
          size={26}
          live={!bot().deleting}
          working={bot().busy}
        />
        <If when={bot().main}>
          <View
            accessibilityLabel="Main bot"
            class="absolute right-0 bottom-0 size-3 items-center justify-center rounded-full bg-star"
          >
            <Icon name="star" tone="background" size="xs" />
          </View>
        </If>
      </View>
      <View class="flex-1 gap-px">
        <View class="flex-row items-center gap-1">
          <Text class="line-clamp-1 shrink text-sm font-medium text-sidebar-foreground">{bot().name}</Text>
          <If when={bot().muted && !bot().deleting}>
            <Icon name="bell-off" tone="muted" size="xs" label="Muted" />
          </If>
          <If when={bot().watching}>{(label) => <Icon name="eye" tone="muted" size="xs" label={label()} />}</If>
          <View class="flex-1" />
          <If when={bot().waited}>
            {(waited) => <Text class="pl-2 text-xs text-faint-foreground">{waited()}</Text>}
          </If>
        </View>
        <Subtitle bot={bot()} />
      </View>
      <If when={bot().unread}>
        <View accessibilityLabel="Unread" class="size-2 rounded-full bg-primary" />
      </If>
    </BaseButton>
  );
}

/** Each status's icon, by `BotItem.status`, as the GPUI sidebar marks it;
 * a message and work have none, and a bot parked on others shows their
 * faces instead of the hourglass. */
const STATUS_ICONS: Record<string, IconName> = {
  waiting: "hourglass",
  queued: "clock",
  answer: "circle-question-mark",
  approval: "badge-check",
  takeover: "laptop",
  has_computer: "laptop",
  credentials: "lock-keyhole",
  stopping: "square",
  stopped: "pause",
  failed: "circle-x",
  uncertain: "triangle-alert",
  deleting: "trash",
};

/** The icon's tone by status: work in the primary color, a need in the
 * warning one, a failure in the destructive one; muted while disconnected. */
function statusTone(status: string): IconTone {
  if (link().live !== "live") return "muted";
  if (status === "working") return "primary";
  if (["answer", "approval", "takeover", "credentials"].includes(status)) return "warning";
  if (status === "failed" || status === "uncertain") return "destructive";
  return "muted";
}

/** The line under a bot's name, as the GPUI sidebar draws it: the working
 * dots, the faces of the bots it waits on or its status's icon, then the
 * status in muted words. */
function Subtitle(props: { bot: BotItem }) {
  const bot = () => props.bot;
  const faces = () => (bot().status === "waiting" ? bot().waitingOn : []);
  const icon = () => (faces().length > 0 ? undefined : STATUS_ICONS[bot().status]);
  return (
    <View class="min-w-0 flex-row items-center gap-1">
      <If when={bot().busy}>
        <Text class="text-[12.5px] leading-[17px] text-primary">•••</Text>
      </If>
      <If when={faces().length > 0}>
        <Faces faces={faces()} />
      </If>
      <If when={icon()}>{(name) => <Icon name={name()} tone={statusTone(bot().status)} size="xs" />}</If>
      <Text class="min-w-0 flex-1 line-clamp-1 text-[12.5px] leading-[17px] text-muted-foreground">
        {bot().statusText}
      </Text>
    </View>
  );
}

/** Up to three overlapping faces, each 14 points, as the GPUI app stacks
 * the bots a bot waits on. */
export function Faces(props: { faces: Face[] }) {
  return (
    <View class="flex-row">
      <Each of={props.faces} key={(face) => face.id}>
        {(face, index) => (
          <View class={index() > 0 ? "-ml-[5px]" : ""}>
            <BotAvatar shape={face().avatarShape} color={face().avatarColor} size={14} />
          </View>
        )}
      </Each>
    </View>
  );
}

/** A category's menu, as the GPUI sidebar has it: rename it, or delete it
 * (its bots move to Unassigned). Unassigned has none. */
async function openCategoryMenu(category: string, at?: { x: number; y: number }) {
  if (!isAvailable) return;
  const connected = link().session !== 0;
  await showMenu(
    [
      {
        label: "Rename category…",
        disabled: !connected,
        onSelect: () => openDialog({ kind: "category", category }),
      },
      { type: "separator" },
      { label: "Delete category…", disabled: !connected, onSelect: () => deleteCategory(category) },
    ],
    at,
  );
}

async function deleteCategory(category: string) {
  const form = await Categories.openEditor(category);
  try {
    const prompt = await Categories.deletePrompt(form);
    if (await confirm(prompt.title, prompt.confirmation, "Delete")) {
      await Categories.deleteCategory(form).catch(alertProblem("Couldn't delete the category"));
    }
  } catch (error) {
    alertProblem("Couldn't delete the category")(error);
  } finally {
    Categories.close(form);
  }
}

/** A bot's menu: move it, mark it read or unread, mute it, rename it or
 * delete it. Each item's label says what it does now. */
async function openBotMenu(bot: BotItem, at?: { x: number; y: number }) {
  if (!isAvailable || bot.deleting) return;
  const move = await moveItems(bot.id);
  // As the GPUI bot menu: a silenced bot (muted, not waiting on the owner)
  // has no read mark to toggle, and the main bot's Delete shows disabled.
  const silenced = bot.muted && !bot.needsYou;
  const items: (MenuItem | false)[] = [
    { label: "Move to", submenu: move.items, disabled: !move.movable || bot.main },
    !silenced && {
      label: bot.read ? "Mark as unread" : "Mark as read",
      onSelect: () => Session.setRead(bot.id, !bot.read).catch(alertProblem("Couldn't mark it")),
    },
    {
      label: bot.muted ? "Unmute bot" : "Mute bot",
      onSelect: () => Session.setMuted(bot.id, !bot.muted).catch(alertProblem("Couldn't change the mute")),
    },
    { label: "Rename bot", onSelect: () => editBot(bot.id) },
    { type: "separator" },
    { label: "Delete bot…", shortcut: "mod+shift+d", disabled: bot.main, onSelect: () => deleteBot(bot.id) },
  ];
  await showMenu(items, at);
}

/** The "Move to" submenu: Unassigned and each category, the bot's checked,
 * read from a category picker. */
async function moveItems(bot: string): Promise<{ items: MenuItem[]; movable: boolean }> {
  const form = await Categories.openPicker(bot);
  const options = await Categories.picker(form)
    .then((state) => state().options)
    .finally(() => Categories.close(form));
  // The categories, then Unassigned below a separator, as the GPUI menu
  // lists them; the bot's own place is checked and cannot be picked.
  const ordered = [...options.filter((o) => o.id != null), ...options.filter((o) => o.id == null)];
  const items: MenuItem[] = ordered.map((option) => ({
    label: option.label,
    checked: option.picked,
    disabled: option.picked,
    // The move's outcome shows in the list; a refusal says why.
    onSelect: () => moveBotTo(bot, option.id ?? null),
  }));
  const categories = options.filter((o) => o.id != null).length;
  if (categories > 0 && categories < items.length) items.splice(categories, 0, { type: "separator" });
  return { items, movable: categories > 0 };
}

/** What the list says while it has no bots. */
function Placeholder() {
  const text = () => (botList().loaded ? "No bots yet." : "Loading bots…");
  return (
    <View class="items-center px-4 py-10">
      <Text class="text-center text-xs text-muted-foreground">{text()}</Text>
    </View>
  );
}

/** The live connection's trouble, under the brand. */
function ConnectionNote() {
  const text = () => {
    const now = link();
    if (now.live === "offline") return `Disconnected — retrying. ${now.problem ?? ""}`.trim();
    if (now.live === "unauthorized") return "The server rejected the owner key.";
    return null;
  };
  return (
    <If when={text()}>
      {(note) => (
        <View class="mx-2 mb-1 rounded-(--radius) bg-secondary px-2 py-1.5">
          <Text class="text-xs leading-4 text-destructive">{note()}</Text>
        </View>
      )}
    </If>
  );
}


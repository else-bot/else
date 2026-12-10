// The sidebar: the brand and New Bot, the bot list in its sections (the
// main bot, those waiting on the owner, then each category; a category
// folds away), and New Category. Rows select a bot; the secondary button
// opens a bot's menu. With the focus in the list, ↑ and ↓ (Ctrl+P and
// Ctrl+N) move the selection and Enter goes to the composer.
import { keymap, List, signal, Text, View, type ViewRef } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { isAvailable, type MenuItem } from "nsh/desktop";
import { showMenu } from "../ui/ContextMenu";
import { type BotItem, type BotLine, BotAvatar, Categories, Session } from "else-native";
import { botList, link } from "else-native/session";
import { IconButton, label as shortcutLabel } from "../ui/Button";
import { openSettings } from "../settings/sheet";
import { alertProblem, confirm } from "../ui/Dialog";
import { Icon, type IconName } from "../ui/Icon";
import { pointerOff, pointerOn } from "./warm";
import {
  deleteBot,
  editBot,
  focusComposer,
  focusSidebar,
  moveSelection,
  newBot,
  newCategory,
  openDialog,
  registerSidebar,
  select,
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
    <If when={props.line.header} else={<BotRow bot={props.line.bot!} />}>
      {(header) => (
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
            {props.line.key === "waiting" ? "Needs you" : header().title}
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
      )}
    </If>
  );
}

function BotRow(props: { bot: BotItem }) {
  const bot = () => props.bot;
  const isSelected = () => selected() === bot().id;
  const tone = () =>
    bot().working
      ? "text-primary"
      : bot().needsYou
        ? "text-warning"
        : bot().problem
          ? "text-destructive"
          : "text-muted-foreground";
  return (
    <BaseButton
      onPress={() => {
        select(bot().id);
        // The list takes the keyboard, as the GPUI sidebar does: ↑ and ↓ go on from here.
        focusSidebar();
      }}
      onContextMenu={(e) => openBotMenu(bot(), e.pagePosition)}
      onMouseEnter={() => pointerOn(bot().id)}
      onMouseLeave={pointerOff}
      accessibilityLabel={`${bot().name}, ${bot().subtitle}`}
      accessibilityState={{ selected: isSelected() }}
      testID={`bot-${bot().id}`}
      class={`min-h-[42px] cursor-pointer flex-row items-center gap-2.5 rounded-(--radius) px-2 py-[3px] ${
        isSelected() ? "bg-selected" : "hover:bg-hover"
      } ${bot().muted && !isSelected() ? "opacity-60" : ""}`}
    >
      <View class="size-[30px] items-center justify-center">
        <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={26} live working={bot().working} />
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
          <If when={bot().muted}>
            <Icon name="bell-off" tone="muted" size="xs" label="Muted" />
          </If>
          <View class="flex-1" />
          <If when={bot().waited}>
            {(waited) => <Text class="pl-2 text-xs text-faint-foreground">{waited()}</Text>}
          </If>
        </View>
        <Subtitle bot={bot()} tone={tone()} />
      </View>
      <If when={bot().unread}>
        <View accessibilityLabel="Unread" class="size-2 rounded-full bg-primary" />
      </If>
    </BaseButton>
  );
}

/** What a waiting bot needs, by `BotItem.need`, as the GPUI sidebar marks it. */
const NEED_ICONS: Record<string, IconName> = {
  answer: "circle-question-mark",
  approval: "badge-check",
  takeover: "laptop",
  credentials: "lock-keyhole",
};

/** The line under a bot's name, as the GPUI sidebar draws it: a waiting
 * bot's need with its icon in the warning tone over muted words, the
 * working dots, else its newest reply. */
function Subtitle(props: { bot: BotItem; tone: string }) {
  const bot = () => props.bot;
  return (
    <View class="min-w-0 flex-row items-center gap-1">
      <If when={NEED_ICONS[bot().need]}>{(icon) => <Icon name={icon()} tone="warning" size="xs" />}</If>
      <If when={bot().working}>
        <Text class="text-[12.5px] leading-[17px] text-primary">•••</Text>
      </If>
      <Text
        class={`min-w-0 flex-1 line-clamp-1 text-[12.5px] leading-[17px] ${
          bot().need || bot().working ? "text-muted-foreground" : props.tone
        }`}
      >
        {bot().needLabel || (bot().working ? "Working" : bot().subtitle)}
      </Text>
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
    if (await confirm(prompt.title, prompt.description, "Delete")) {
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
  if (!isAvailable) return;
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
  move.done();
}

/** The "Move to" submenu: Unassigned and each category, the bot's checked,
 * from a category picker kept open until the move it starts settles. */
async function moveItems(bot: string): Promise<{ items: MenuItem[]; movable: boolean; done: () => void }> {
  const form = await Categories.openPicker(bot);
  const state = await Categories.picker(form);
  let moving = false;
  // The categories, then Unassigned below a separator, as the GPUI menu
  // lists them; the bot's own place is checked and cannot be picked.
  const options = state().options;
  const ordered = [...options.filter((o) => o.id != null), ...options.filter((o) => o.id == null)];
  const items: MenuItem[] = ordered.map((option) => ({
    label: option.label,
    checked: option.picked,
    disabled: option.picked,
    onSelect: () => {
      moving = true;
      // The move's outcome shows in the list; a refusal says why.
      Categories.pickCategory(form, option.id ?? null)
        .catch(alertProblem("Couldn't move the bot"))
        .finally(() => Categories.close(form));
    },
  }));
  const categories = options.filter((o) => o.id != null).length;
  if (categories > 0 && categories < items.length) items.splice(categories, 0, { type: "separator" });
  return { items, movable: categories > 0, done: () => moving || Categories.close(form) };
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


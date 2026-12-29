// The bot list: every bot of the server, those waiting on the owner first,
// in sections as the desktop's sidebar lays them out. A search narrows it.
import { effect, Image, List, signal, Text, token, View } from "nsh";
import { AlertDialog, Button, ContextMenu, Input, NavPage } from "nsh/base";
import type { MenuItem } from "nsh/desktop";
import { Haptics } from "nsh/mobile";
import { type BotItem, BotAvatar, type BotLine, type ServerItem, Session } from "else-native";
import { botList, link } from "else-native/session";
import bellSlash from "../../assets/bell-slash.svg";
import magnifyingGlass from "../../assets/magnifyingglass.svg";
import { SwipeRow, type SwipeAction } from "../components/Swipe";
import { nav } from "../nav";
import { message } from "else-native/scope";

export function BotList() {
  const refreshing = signal(false);
  const servers = signal<ServerItem[]>([]);
  // The More menu lists the saved servers; they change with the server in use.
  effect(() => {
    link().origin;
    Session.servers().then(servers.set);
  });
  const refresh = async () => {
    refreshing.set(true);
    try {
      await Session.refresh();
    } finally {
      refreshing.set(false);
    }
  };
  // A function, so the menu follows the servers and the host.
  const more = (): MenuItem[] => [
    { label: "Categories", symbol: "folder", onSelect: () => nav().push({ name: "categories" }) },
    {
      label: "Servers",
      inline: true,
      submenu: servers().map((server) => ({
        label: server.label,
        checked: server.active,
        onSelect: () => {
          if (!server.active) Session.switchTo(server.origin).catch(showError("Couldn't switch servers"));
        },
      })),
    },
    { label: "Add Server…", symbol: "plus", onSelect: () => nav().push({ name: "add-server" }) },
    {
      label: `Disconnect from ${link().host ?? "this server"}`,
      symbol: "rectangle.portrait.and.arrow.right",
      destructive: true,
      onSelect: confirmDisconnect,
    },
  ];
  return (
    <NavPage
      title="Bots"
      headerLargeTitle
      ios={{
        headerRightItems: [
          { key: "new-bot", systemItem: "compose", label: "New Bot", onPress: () => nav().push({ name: "new-bot" }) },
          { key: "more", symbol: "ellipsis.circle", label: "More", menu: more() },
        ],
      }}
    >
      <List
        each={botList().lines}
        keyExtractor={(line) => line.key}
        estimatedItemSize={76}
        refreshing={refreshing()}
        onRefresh={refresh}
        keyboardDismissMode="on-drag"
        // A tap on a result or Clear works while the keyboard is up.
        keyboardShouldPersistTaps="handled"
        class="flex-1 bg-chat"
        contentClass="pb-[env(safe-area-inset-bottom)]"
        header={
          <View>
            <Banner />
            <SearchField />
          </View>
        }
        empty={<Placeholder />}
      >
        {(line) => <Line line={line()} />}
      </List>
    </NavPage>
  );
}

function Line(props: { line: BotLine }) {
  return (
    <If when={props.line.header} else={<BotRow bot={props.line.bot!} />}>
      {(header) => (
        <Button
          onPress={() => header().collapsible && Session.toggleSection(header().section)}
          accessibilityLabel={`${header().title}, ${header().count}`}
          accessibilityState={{ expanded: header().collapsible ? !header().collapsed : undefined }}
          class="flex-row items-center gap-2 px-4 pt-4 pb-1.5"
        >
          <Text class="flex-1 text-[13px] font-semibold text-muted-foreground">{header().title.toUpperCase()}</Text>
          <Text class="text-[13px] text-muted-foreground">
            {header().collapsible ? `${header().count}  ${header().collapsed ? "›" : "⌄"}` : `${header().count}`}
          </Text>
        </Button>
      )}
    </If>
  );
}

function BotRow(props: { bot: BotItem }) {
  const bot = () => props.bot;
  const items = () => [
    // Each action's id says what it does: an open menu keeps its items
    // while a live update changes the bot.
    {
      id: bot().read ? "mark-unread" : "mark-read",
      label: bot().read ? "Mark as Unread" : "Mark as Read",
      icon: bot().read ? "envelope.badge" : "envelope.open",
    },
    { id: bot().muted ? "unmute" : "mute", label: bot().muted ? "Unmute" : "Mute", icon: bot().muted ? "bell" : "bell.slash" },
    ...(bot().main ? [] : [{ id: "delete", label: "Delete", icon: "trash", destructive: true }]),
  ];
  // The same actions behind the row, as the Rust list colors them.
  const leading = (): SwipeAction[] => [
    { id: bot().read ? "mark-unread" : "mark-read", label: bot().read ? "Unread" : "Read", tint: "#2b88fb" },
  ];
  const trailing = (): SwipeAction[] => [
    ...(bot().main ? [] : [{ id: "delete", label: "Delete", tint: "#ff3b30" }]),
    { id: bot().muted ? "unmute" : "mute", label: bot().muted ? "Unmute" : "Mute", tint: "#5856d6" },
  ];
  const act = ({ id }: { id: string }) => {
    const { id: botId, name } = bot();
    if (id === "mark-read" || id === "mark-unread") {
      Session.setRead(botId, id === "mark-read").then(() => Haptics.selection(), showError("Couldn't mark it"));
    }
    if (id === "mute" || id === "unmute") {
      Session.setMuted(botId, id === "mute").then(() => Haptics.selection(), showError("Couldn't mute it"));
    }
    if (id === "delete") confirmDelete(botId, name);
  };
  return (
    <ContextMenu
      items={items()}
      onSelect={act}
      trigger={
        <SwipeRow
          label={`${bot().name}, ${bot().subtitle}`}
          leading={leading()}
          trailing={trailing()}
          onPress={() => nav().push({ name: "chat", bot: bot().id, title: bot().name })}
          onAction={(id) => act({ id })}
          resetKey={`${bot().id}:${bot().read}:${bot().muted}:${bot().main}`}
        >
          <View class="flex-row items-center pl-4">
            <View class="w-3.5 items-center">
              <If when={bot().unread}>
                <View class="size-2.5 rounded-full bg-primary" />
              </If>
            </View>
            <View class="ml-1">
              <BotAvatar shape={bot().avatarShape} color={bot().avatarColor} size={48} />
            </View>
            <View class="ml-3 flex-1 gap-0.5 border-b-[0.5px] border-border py-[11px] pr-4">
              <View class="flex-row items-center gap-2">
                <Text class="line-clamp-1 flex-1 text-[17px] font-semibold text-foreground">
                  {bot().name}
                </Text>
                <If when={bot().muted}>
                  <Image
                      src={bellSlash}
                      accessibilityLabel="Muted"
                      class="size-3.5"
                      style={{ tintColor: token("muted-foreground") }}
                    />
                </If>
                <Text class="text-[15px] text-muted-foreground">{bot().time}</Text>
              </View>
              <Text
                            class={`line-clamp-2 text-[15px] leading-5 ${
                  bot().needsYou ? "text-warning" : bot().problem ? "text-destructive" : "text-muted-foreground"
                }`}
              >
                {bot().subtitle}
              </Text>
            </View>
          </View>
        </SwipeRow>
      }
    />
  );
}

/** The search field atop the list, as Messages has it. */
function SearchField() {
  return (
    <View class="mx-4 mt-1 mb-2 min-h-9 flex-row items-center gap-1 rounded-[10px] bg-muted px-2">
      <Image src={magnifyingGlass} class="size-4" style={{ tintColor: token("muted-foreground") }} />
      <Input
        value={botList().query}
        onChange={({ value }) => Session.search(value)}
        placeholder="Search"
        accessibilityLabel="Search bots"
        autoCapitalize="none"
        autoCorrect={false}
        returnKeyType="search"
        class="min-h-9 flex-1 text-[17px] text-foreground"
      />
      <If when={botList().query !== ""}>
        <Button onPress={() => Session.search("")} accessibilityLabel="Clear search" class="p-1 active:opacity-50">
          <Text class="text-muted-foreground">✕</Text>
        </Button>
      </If>
    </View>
  );
}

/** The live connection's problem, when it has one. */
function Banner() {
  const message = () => {
    const now = link();
    if (now.live === "offline") return `Reconnecting… ${now.problem ?? ""}`;
    if (now.live === "unauthorized") {
      return "The server rejected the owner key. Disconnect and connect again with the current key.";
    }
    return null;
  };
  return (
    <If when={message()}>
      {(text) => (
        <View class="mx-4 my-2 rounded-[10px] bg-muted px-4 py-3">
          <Text class="text-[13px] leading-[18px] text-muted-foreground">{text()}</Text>
        </View>
      )}
    </If>
  );
}

function Placeholder() {
  const message = () => {
    if (!botList().loaded) return "Loading bots…";
    if (botList().searching) return "No bots match.";
    return "No bots yet. Tap Compose to create one.";
  };
  return (
    <View class="items-center px-6 py-20">
      <Text class="text-center text-[15px] text-muted-foreground">{message()}</Text>
    </View>
  );
}

async function confirmDisconnect() {
  const { action } = await AlertDialog.show({
    title: "Disconnect from this server?",
    description: "Its owner key is removed from this iPhone. You can connect again with the key.",
    actions: [
      { id: "cancel", label: "Cancel", role: "cancel" },
      { id: "disconnect", label: "Disconnect", role: "destructive" },
    ],
  });
  if (action === "disconnect") await Session.disconnect().catch(showError("Couldn't disconnect"));
}

async function confirmDelete(bot: string, name: string) {
  const { action } = await AlertDialog.show({
    title: `Delete ${name}?`,
    description: "Any work in progress stops and the bot leaves your list. Its history, memory and files are kept.",
    actions: [
      { id: "cancel", label: "Cancel", role: "cancel" },
      { id: "delete", label: "Delete", role: "destructive" },
    ],
  });
  if (action !== "delete") return;
  try {
    await Session.deleteBot(bot);
    Haptics.notification("success");
  } catch (error) {
    showError("Couldn't delete the bot")(error);
  }
}

/** Shows what went wrong in an alert titled `title`. */
function showError(title: string) {
  return (error: unknown) => {
    const description = message(error);
    AlertDialog.show({ title, description, actions: [{ id: "ok", label: "OK", role: "cancel" }] });
  };
}

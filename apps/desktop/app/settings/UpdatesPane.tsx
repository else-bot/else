// Settings › Updates: this app's updates, or a server's (the local
// installation's, `target="server"`, or a saved server's, by its origin).
// The updater and its wording are Rust's (`else-native-desktop`'s
// `Updates`); this pane draws the status card, its action, why an update
// waits, the installer's output and when releases were checked. An app
// restart quits the app once the installed one is scheduled to open.
import { Application, isAvailable } from "nsh/desktop";
import { Clipboard, effect, type ScrollRef, Scroll, signal, Text, untracked, View } from "nsh";
import { type UpdatePane, Updates } from "else-native-desktop";
import { follow } from "else-native/session";
import { message } from "else-native/scope";
import { Button, IconButton } from "../ui/Button";
import { Icon, type IconName, type IconTone } from "../ui/Icon";

const EMPTY: UpdatePane = {
  heading: "App updates",
  headingDetail: "The desktop app on this computer. Your servers keep running.",
  title: "Checking for updates",
  description: "Looking for the latest stable release.",
  icon: "refresh-cw",
  tone: "muted",
  loading: true,
  versions: null,
  primary: null,
  blocker: null,
  output: "",
  outputRelevant: false,
  outputOpens: false,
  outputStatus: "Output",
  operation: "idle",
  source: null,
  checkedAt: null,
  idle: false,
  checking: true,
  restartScheduled: false,
};

const TONES: Record<string, IconTone> = {
  muted: "muted",
  foreground: "foreground",
  success: "success",
  warning: "warning",
  danger: "destructive",
};

const TEXT_TONES: Record<string, string> = {
  muted: "text-muted-foreground",
  foreground: "text-foreground",
  success: "text-success",
  warning: "text-warning",
  danger: "text-destructive",
};

/** The Updates pane for `target`: `"app"` (the default), `"server"` for the
 * local installation's server, or a saved server's origin; `name` is the
 * server's name in its wording. */
export function UpdatesPane(props: { target?: string; name?: string | null }) {
  const target = props.target ?? "app";
  const pane = follow<UpdatePane>(Updates.watch(target, props.name ?? null), EMPTY, (problem) => ({
    ...EMPTY,
    title: "Couldn't check for updates",
    description: problem,
    icon: "triangle-alert",
    tone: "warning",
    loading: false,
    checking: false,
  }));
  // The reader's choice to show or hide the output for the operation
  // shown; `null` follows the operation's default.
  const outputOpen = signal<boolean | null>(null);
  const feedback = signal<string | null>(null);
  let operation = untracked(pane).operation;
  // Opening the pane checks again, as GPUI's does, unless a check or an
  // update runs: once, when the updater's state first arrives.
  let opened = false;
  effect(() => {
    const now = pane();
    if (opened || now === EMPTY) return;
    opened = true;
    if (now.idle && !now.checking) {
      try {
        Updates.check(target);
      } catch {
        // Its state says why it cannot check.
      }
    }
  });
  effect(() => {
    const now = pane();
    if (now.operation !== operation) {
      operation = now.operation;
      outputOpen.set(null);
    }
    if (now.restartScheduled && isAvailable) Application.quit();
  });
  const outputVisible = () => {
    const now = pane();
    return now.outputRelevant && (outputOpen() ?? now.outputOpens);
  };

  function act(action: string) {
    feedback.set(null);
    try {
      if (action === "check") Updates.check(target);
      else if (action === "install") Updates.install(target);
      else if (action === "restart") Updates.restart(target);
    } catch (error) {
      feedback.set(message(error));
    }
  }

  return (
    <View class="min-h-0 flex-1 gap-4">
      <View class={outputVisible() ? "min-h-0 flex-1 gap-3" : "gap-4"}>
        <If when={!outputVisible()}>
          <View class="gap-1">
            <Text role="header" class="text-[15px] font-semibold text-foreground">
              {pane().heading}
            </Text>
            <Text class="text-xs text-muted-foreground">{pane().headingDetail}</Text>
          </View>
        </If>
        <View class="flex-row items-start gap-3 rounded-(--radius-lg) border border-border bg-card p-4">
          <View class="size-10 items-center justify-center rounded-(--radius) bg-background">
            <If
              when={pane().loading}
              else={<Icon name={pane().icon as IconName} tone={TONES[pane().tone]} size="lg" />}
            >
              <View class="animate-spin">
                <Icon name="loader-circle" tone={TONES[pane().tone]} size="lg" />
              </View>
            </If>
          </View>
          <View class="min-w-0 flex-1 gap-1">
            <Text class="text-[15px] leading-5 font-semibold text-foreground">{pane().title}</Text>
            <Text class="text-xs leading-[18px] text-muted-foreground">{pane().description}</Text>
            <If when={pane().versions}>
              {(versions) => <Text class="text-xs text-muted-foreground">{versions()}</Text>}
            </If>
            <If when={pane().primary || pane().outputRelevant}>
              <View class="flex-row gap-2 pt-3">
                <If when={pane().primary}>
                  {(primary) => (
                    <Button
                      label={primary().label}
                      variant="primary"
                      disabled={primary().disabled}
                      onPress={() => act(primary().action)}
                    />
                  )}
                </If>
                <If when={pane().outputRelevant}>
                  <Button
                    label={outputVisible() ? "Hide output" : "Show output"}
                    onPress={() => outputOpen.set(!untracked(outputVisible))}
                  />
                </If>
              </View>
            </If>
          </View>
        </View>
        <If when={pane().blocker}>
          {(notice) => (
            <View class="flex-row items-start gap-2.5 rounded-(--radius-lg) border border-border p-3">
              <Icon name={notice().icon as IconName} tone={TONES[notice().tone]} size="md" />
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class={`text-[13px] font-medium ${TEXT_TONES[notice().tone] ?? "text-foreground"}`}>
                  {notice().label}
                </Text>
                <Text class="text-xs leading-[18px] text-muted-foreground">{notice().detail}</Text>
              </View>
            </View>
          )}
        </If>
        <If when={outputVisible()}>
          <Output output={pane().output} status={pane().outputStatus} />
        </If>
      </View>
      <If when={feedback()}>{(why) => <Text class="text-xs text-destructive">{why()}</Text>}</If>
      <If when={pane().source}>
        {(source) => (
          <View class="flex-row items-center justify-between gap-3">
            <Text class="min-w-0 flex-1 text-xs text-muted-foreground">
              {[source(), checked(pane().checkedAt ?? null), "Checks on launch and every 4 hours"]
                .filter((part) => part !== null)
                .join(" · ")}
            </Text>
            <If when={pane().idle}>
              <Button label="Check again" variant="ghost" size="sm" disabled={pane().checking} onPress={() => act("check")} />
            </If>
          </View>
        )}
      </If>
    </View>
  );
}

/** `Checked 14:05`, in local time. */
function checked(at: number | null): string | null {
  if (at === null) return null;
  const time = new Date(at);
  const two = (n: number) => String(n).padStart(2, "0");
  return `Checked ${two(time.getHours())}:${two(time.getMinutes())}`;
}

/** The installer's output: it follows the end while the reader is there. */
function Output(props: { output: string; status: string }) {
  let scroll: ScrollRef | undefined;
  const following = signal(true);
  effect(() => {
    props.output;
    if (untracked(following)) scroll?.scrollToEnd({ animated: false });
  });
  return (
    <View class="min-h-[144px] flex-1 overflow-hidden rounded-(--radius-lg) border border-border bg-card">
      <View class="flex-row items-center gap-2 border-b border-border px-3 py-2">
        <Icon name="terminal" tone="muted" />
        <Text class="font-mono text-xs text-foreground">elsebot update</Text>
        <Text class="text-xs text-muted-foreground">{props.status}</Text>
      </View>
      <Scroll
        ref={(ref: ScrollRef) => {
          scroll = ref;
        }}
        class="min-h-0 flex-1"
        contentClass="p-3"
        scrollEventThrottle={50}
        onScroll={(event) => {
          const end = event.contentSize.height - event.size.height;
          following.set(end - event.offset.y < 8);
        }}
      >
        <If
          when={props.output !== ""}
          else={<Text class="font-mono text-xs text-muted-foreground">Output will appear here when the update starts.</Text>}
        >
          <Text accessibilityLabel="Update command output" testID="updates-output" class="select-text font-mono text-xs leading-[18px] text-foreground">
            {props.output}
          </Text>
        </If>
      </Scroll>
      <View class="flex-row items-center gap-2 border-t border-border px-3 py-1.5">
        <Text class="flex-1 text-xs text-muted-foreground">{following() ? "Following output" : "Scroll paused"}</Text>
        <If when={!following()}>
          <Button
            label="Jump to latest"
            size="sm"
            onPress={() => {
              following.set(true);
              scroll?.scrollToEnd({ animated: true });
            }}
          />
        </If>
        <IconButton
          icon="copy"
          size="sm"
          label="Copy update output"
          disabled={props.output === ""}
          onPress={() => Clipboard.writeText(props.output)}
        />
      </View>
    </View>
  );
}

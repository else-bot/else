// The first screen, while no server is open: the server on this computer
// (connected to, or started when it is installed) or a server elsewhere,
// whose address and owner key are checked before they are saved
// (`connectForm`). A wide window shows the app's story beside it.
import { computed, signal, Text, View, windowSize } from "nsh";
import { connectForm } from "else-native/session";
import { abandonLocal, launch, localCard, localSaveProblem, resumeLocal, startLocal } from "../local";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";

/** The window is wide enough for the story beside the form. */
const STORY_MIN_WIDTH = 760;

export function Connect(props: { problem: string | null; autoStart?: boolean }) {
  // A launcher that names a server elsewhere opens on the remote form.
  const page = signal<"welcome" | "remote">(!launch.local && launch.seedAddress ? "remote" : "welcome");
  const form = connectForm();
  if (launch.seedAddress) form.address.set(launch.seedAddress);
  if (launch.seedKey) form.key.set(launch.seedKey);
  if (props.autoStart) resumeLocal();

  function remote() {
    abandonLocal();
    page.set("remote");
  }

  return (
    <View class="flex-1 flex-row bg-background">
      <If when={windowSize().width >= STORY_MIN_WIDTH}>
        <Story />
      </If>
      <View class="flex-1 items-center justify-center px-7 py-7">
        <View class="w-[380px] max-w-full">
          {() =>
            page() === "welcome" ? (
              <Welcome problem={props.problem} onRemote={remote} />
            ) : (
              <Remote form={form} problem={props.problem} onBack={() => page.set("welcome")} />
            )
          }
        </View>
      </View>
    </View>
  );
}

function Welcome(props: { problem: string | null; onRemote: () => void }) {
  const here = launch.here;
  const failure = computed(() => localCard().problem ?? localSaveProblem() ?? props.problem);
  return (
    <View>
      <Heading text={`Start on ${here}`} />
      {() => {
        const local = launch.local;
        if (!local) {
          const missing = launch.missing;
          return (
            <View>
              <Intro text="Connect to the else.bot server you use." />
              <If when={failure()}>{(why) => <Notice title="Cannot use the saved server" text={why()} />}</If>
              <If when={missing}>{(why) => <Notice title={why().title} text={why().text} />}</If>
              <Button label="Connect to a remote server" variant="primary" grow onPress={props.onRemote} />
            </View>
          );
        }
        return <LocalCardView address={local.address} managed={local.managed} failure={failure} onRemote={props.onRemote} />;
      }}
    </View>
  );
}

function LocalCardView(props: {
  address: string;
  managed: boolean;
  failure: () => string | null;
  onRemote: () => void;
}) {
  const here = launch.here;
  const card = localCard;
  const loaded = () => card().key === "loaded";
  const busy = () => card().phase !== null;
  const incomplete = () => {
    const failure = props.failure();
    if (failure) return failure;
    const now = card();
    if (now.key === "missing") {
      return "No local key was found. Finish installing the local server, then try again. You can also connect to a remote server.";
    }
    if (now.key === "unreadable") return now.keyProblem;
    return null;
  };
  const pill = () => {
    const phase = card().phase;
    if (phase === "starting" || phase === "waiting") return { text: "Starting", tone: "text-warning" };
    if (loaded()) return { text: "Configured", tone: "text-success" };
    return { text: "Setup needed", tone: "text-warning" };
  };
  const label = () => {
    switch (card().phase) {
      case "connecting":
        return "Connecting…";
      case "starting":
        return "Starting local server…";
      case "waiting":
        return "Waiting for the local server…";
    }
    if (incomplete()) return "Try local again";
    return props.managed ? "Start local" : "Connect locally";
  };
  const shownKey = () => {
    const key = card().key;
    if (key === "loaded") return "•••••••••••• · loaded";
    if (key === "unreadable") return "Cannot be read";
    return "Not found";
  };
  return (
    <View>
      <Intro text={loaded() ? "Your local address and key are filled in." : "Set up your local connection to get started."} />
      <If when={incomplete()}>
        {(why) => <Notice title={loaded() ? "Could not connect" : "Local setup is incomplete"} text={why()} />}
      </If>
      <View class="mb-5 rounded-[9px] border border-primary/30 bg-secondary p-[15px]">
        <View class="mb-[13px] flex-row items-center gap-2.5">
          <View class="size-[34px] items-center justify-center rounded-[7px] border border-border bg-background">
            <Icon name="laptop" size="md" />
          </View>
          <View class="min-w-0 flex-1">
            <Text class="text-[13px] font-medium text-foreground">{capitalized(here)}</Text>
            <Text class="text-xs text-muted-foreground">{props.managed ? "Local server" : "Development server"}</Text>
          </View>
          <Text class={`text-xs ${pill().tone}`}>{`● ${pill().text}`}</Text>
        </View>
        <View class="gap-1.5 border-t border-border pt-[11px]">
          <Fact name="Address" value={props.address} />
          <Fact name="Owner key" value={shownKey()} />
        </View>
      </View>
      <View class="gap-2">
        <Button
          label={label()}
          variant="primary"
          grow
          disabled={busy()}
          onPress={() => {
            startLocal();
          }}
        />
        <Button label="Edit configuration" grow disabled={busy()} onPress={props.onRemote} />
      </View>
      <Footnote text="Use Edit configuration to connect to a server on another machine." />
    </View>
  );
}

function Remote(props: { form: ReturnType<typeof connectForm>; problem: string | null; onBack: () => void }) {
  const form = props.form;
  const failure = () => form.problem() ?? props.problem;
  return (
    <View>
      <View class="flex-row pb-4">
        <Button label="Back to local setup" icon="chevron-left" variant="ghost" size="sm" onPress={props.onBack} />
      </View>
      <Heading text="Connect to a remote server" />
      <Intro text="Use the address and owner key from the machine running your else.bot server." />
      <View class="mb-4">
        <Field
          label="Server address"
          testID="address"
          value={form.address()}
          onChange={form.address.set}
          placeholder="https://else.example.com"
          help="Use HTTPS, a Tailscale IP, or a local SSH tunnel."
          autoFocus
        />
      </View>
      <View class="mb-4">
        <Field
          label="Owner key"
          testID="key"
          value={form.key()}
          onChange={form.key.set}
          onSubmit={form.submit}
          placeholder="Paste your owner key"
          masked
          mono
          help="On your server, open ~/.else/data/owner-token."
        />
      </View>
      <If when={failure()}>{(why) => <Notice title="Could not connect" text={why()} />}</If>
      <Button
        label={form.checking() ? "Connecting…" : "Connect to server"}
        variant="primary"
        grow
        disabled={!form.ready()}
        onPress={form.submit}
      />
      <Footnote text="Connection checked before saving." />
    </View>
  );
}

/** The app's story, beside the form in a wide window. */
function Story() {
  return (
    <View class="w-[39%] items-start justify-center border-r border-border bg-sidebar p-[30px]">
      <View class="mb-[23px] size-[52px] items-center justify-center rounded-[14px] bg-foreground">
        <Text class="text-[28px] font-semibold text-background">e.</Text>
      </View>
      <View class="mb-3.5">
        <Text class="text-[23px] leading-[29px] font-medium text-foreground">Your bots.</Text>
        <Text class="text-[23px] leading-[29px] font-medium text-foreground">
          {launch.here === "this Mac" ? "On your Mac." : "On your machine."}
        </Text>
      </View>
      <Text class="text-xs leading-[21px] text-muted-foreground">Create a bot for each project.</Text>
      <Text class="text-xs leading-[21px] text-muted-foreground">Give it a task and follow its work.</Text>
    </View>
  );
}

function Heading(props: { text: string }) {
  return (
    <Text role="header" class="mb-2.5 text-[22px] leading-[27px] font-semibold text-foreground">
      {props.text}
    </Text>
  );
}

function Intro(props: { text: string }) {
  return <Text class="mb-5 text-xs text-muted-foreground">{props.text}</Text>;
}

function Footnote(props: { text: string }) {
  return <Text class="mt-[17px] text-center text-xs text-muted-foreground">{props.text}</Text>;
}

/** Something to fix before connecting. */
function Notice(props: { title: string; text: string }) {
  return (
    <View class="mb-[17px] gap-[3px] rounded-[7px] border border-warning/50 bg-warning/[0.07] p-3">
      <Text class="text-xs font-medium text-foreground">{props.title}</Text>
      <Text class="text-xs text-muted-foreground">{props.text}</Text>
    </View>
  );
}

function Fact(props: { name: string; value: string }) {
  return (
    <View class="flex-row justify-between gap-2">
      <Text class="text-xs text-muted-foreground">{props.name}</Text>
      <Text class="line-clamp-1 min-w-0 shrink font-mono text-xs text-foreground">
        {props.value}
      </Text>
    </View>
  );
}

function capitalized(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

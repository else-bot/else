// The first screen, while no server is saved: a server's address and owner
// key, checked against the server before they are saved (`connectForm`).
// Starting a server on this computer comes in a later version.
import { Text, View } from "nsh";
import { connectForm } from "else-native/session";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { Note, Problem } from "../ui/Text";

export function Connect(props: { problem: string | null }) {
  const form = connectForm();
  return (
    <View class="flex-1 items-center justify-center bg-background p-6">
      <View class="w-[420px] max-w-full gap-5">
        <View class="items-center gap-3">
          <View class="size-14 items-center justify-center rounded-(--radius-lg) bg-primary">
            <Icon name="server" tone="on-primary" size="lg" />
          </View>
          <Text role="header" class="text-xl font-semibold text-foreground">
            Connect to Your Server
          </Text>
          <Text class="text-center text-[13px] leading-5 text-muted-foreground">
            else.bot runs on your own computer. Enter its address and owner key to chat with your bots.
          </Text>
        </View>
        <If when={props.problem}>{(problem) => <Problem text={problem()} />}</If>
        <View class="gap-3 rounded-(--radius-lg) border border-border bg-card p-4">
          <Field
            label="Server address"
            testID="address"
            value={form.address()}
            onChange={form.address.set}
            placeholder="127.0.0.1:7878 or https://…"
            autoFocus
          />
          <Field
            label="Owner key"
            testID="key"
            value={form.key()}
            onChange={form.key.set}
            onSubmit={form.submit}
            masked
            mono
            error={form.problem()}
            help="Read it on the server with: cat ~/.else/data/owner-token"
          />
          <View class="flex-row justify-end">
            <Button
              label={form.checking() ? "Checking…" : "Connect"}
              variant="primary"
              disabled={!form.ready()}
              onPress={form.submit}
            />
          </View>
        </View>
        <Note
          center
          text="Use the server's Tailscale address with Tailscale connected on this computer, or an https:// address."
        />
      </View>
    </View>
  );
}

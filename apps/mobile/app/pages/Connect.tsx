// The connect form: a server's address and owner key, checked against the
// server before they are saved. The first screen, and "Add Server…".
import { Image, Scroll, Text, token, View } from "nsh";
import { Button, Input, NavPage } from "nsh/base";
import { connectForm } from "else-native/session";
import server from "../../assets/server.svg";

export function Connect(props: { first: boolean }) {
  const form = connectForm();
  return (
    <NavPage title={props.first ? "else.bot" : "Add Server"} headerVisible={!props.first}>
      {/* UIKit insets the scroll view around the focused field. */}
      <Scroll
        keyboardDismissMode="interactive"
        keyboardShouldPersistTaps="handled"
        class="flex-1 bg-background"
        contentClass="gap-6 px-4 pt-16 pb-[env(safe-area-inset-bottom)]"
      >
        <View class="items-center gap-4">
          <View class="size-24 items-center justify-center rounded-3xl bg-primary">
            <Image src={server} class="size-12" style={{ tintColor: token("primary-foreground") }} />
          </View>
          <Text class="text-center text-3xl font-bold text-foreground">
            {props.first ? "Connect to Your Server" : "Add a Server"}
          </Text>
          <Text class="text-center text-base text-muted-foreground">
            else.bot runs on your own computer. Enter its address and owner key to chat with your bots from
            this iPhone.
          </Text>
        </View>
        <View class="overflow-hidden rounded-xl bg-card">
          <View class="min-h-11 flex-row items-center border-b border-border pl-4">
            <Text class="w-24 text-base text-foreground">Server</Text>
            <Input
              testID="address"
              accessibilityLabel="Server address"
              value={form.address()}
              onChange={({ value }) => form.address.set(value)}
              placeholder="100.x.y.z:7878 or https://…"
              autoCapitalize="none"
              autoCorrect={false}
              keyboardType="url"
              class="flex-1 py-3 pr-4 text-base text-foreground"
            />
          </View>
          <View class="min-h-11 flex-row items-center pl-4">
            <Text class="w-24 text-base text-foreground">Owner key</Text>
            <Input
              testID="key"
              accessibilityLabel="Owner key"
              value={form.key()}
              onChange={({ value }) => form.key.set(value)}
              onSubmit={form.submit}
              placeholder="Required"
              masked
              autoCapitalize="none"
              autoCorrect={false}
              returnKeyType="go"
              class="flex-1 py-3 pr-4 text-base text-foreground"
            />
          </View>
        </View>
        <Text class="px-4 text-sm text-muted-foreground">
          {form.problem() ??
            "Use the server's Tailscale address with Tailscale connected on this iPhone, or an https:// address. Read the key on the server with: cat ~/.else/data/owner-token"}
        </Text>
        <Button
          disabled={!form.ready()}
          onPress={form.submit}
          class="min-h-12 items-center justify-center rounded-xl bg-primary active:opacity-70 disabled:opacity-40"
        >
          <Text class="text-base font-semibold text-primary-foreground">
            {form.checking() ? "Checking…" : "Connect"}
          </Text>
        </Button>
      </Scroll>
    </NavPage>
  );
}

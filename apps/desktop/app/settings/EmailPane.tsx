// Settings → Email: the inboxes connected for any bot to use. The add form
// shows as the pane loads, as in GPUI: add one with an app password or an
// IMAP server, or by signing in through the browser; optionally a bot
// starts a conversation about it. Remove one for every bot. The password
// stays in this view and goes with the form.
import { cleanup, effect, openUrl, signal, Text, untracked, View } from "nsh";
import { Button as BaseButton, Select } from "nsh/base";
import { type EmailState, type InboxForm, type InboxRow, SettingsEmail } from "else-native";
import { follow } from "else-native/session";
import { type Scope, useScope } from "else-native/scope";
import { select } from "../store";
import { Button, IconButton } from "../ui/Button";
import { confirm } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { Icon } from "../ui/Icon";
import { popupShadow } from "../ui/popup";
import { Note, Problem } from "../ui/Text";
import { GroupedList, ListRow, PageHeading } from "./Kit";
import type { PaneProps } from "./sections";
import { settingsEmailBot } from "./sheet";

const LOADING: EmailState = {
  loaded: false,
  rows: [],
  form: null,
  canAdd: false,
  introducing: null,
  busy: false,
  feedback: null,
  problem: null,
};

type Pane = Scope<number, EmailState>;

const REMOVAL_NOTICE =
  "Your bots lose access to this inbox, and their mail triggers for it stop. The saved sign-in is erased. Messages stay in the mailbox, and you can add the account again.";

export function EmailPane(props: PaneProps) {
  // The sheet builds the pane again when this changes (`openEmailFor`).
  const bot = untracked(settingsEmailBot);
  const pane: Pane = useScope(
    () => SettingsEmail.open(bot),
    (lease) => SettingsEmail.state(lease),
    (lease) => SettingsEmail.close(lease),
    LOADING,
  );
  const state = () => pane.state();
  // A bot whose conversation about the new inbox started: open it.
  effect(() => {
    const lease = pane.handle();
    if (lease === null) return;
    untracked(() => {
      const opened = follow(SettingsEmail.opened(lease), null);
      effect(() => {
        const now = opened();
        if (!now) return;
        untracked(() => {
          select(now.split("#")[0]);
          props.onClose();
        });
      });
    });
  });
  const remove = async (row: InboxRow) => {
    const go = await confirm(`Remove ${row.address}?`, REMOVAL_NOTICE, "Remove account");
    if (go) pane.act((lease) => SettingsEmail.remove(lease, row.id));
  };
  return (
    <View class="flex-1 gap-6" testID="email-pane">
      <PageHeading title="Email" description="Connect an inbox for any of your bots to use when you ask." />
      <If when={state().rows.length > 0}>
        <GroupedList>
          {state().rows.map((row) => (
            <ListRow
              icon="mail"
              title={row.address}
              detail={row.detail}
              trailing={
                <View class="flex-row items-center gap-2">
                  <If when={row.resumable}>
                    <Button
                      label="Resume"
                      accessibilityLabel={`Resume ${row.address}`}
                      disabled={state().busy}
                      onPress={() => pane.act((lease) => SettingsEmail.resume(lease, row.id))}
                    />
                  </If>
                  <IconButton
                    icon="trash"
                    tone="destructive"
                    label={`Remove ${row.address}`}
                    disabled={state().busy}
                    onPress={() => remove(row)}
                  />
                </View>
              }
            />
          ))}
        </GroupedList>
      </If>
      <If
        when={state().form}
        else={
          <If when={state().canAdd}>
            <View class="flex-row">
              <Button
                label="Add email account"
                variant="primary"
                disabled={state().busy}
                onPress={() => pane.act((lease) => SettingsEmail.add(lease))}
              />
            </View>
          </If>
        }
      >
        {(form) => <AddForm pane={pane} form={form()} onDirty={props.onDirty} />}
      </If>
      <If when={state().feedback}>{(text) => <Text class="text-[13px] text-foreground">{text()}</Text>}</If>
      <If when={pane.failed() ?? state().problem}>
        {(text) => (
          <View class="items-start gap-2">
            <Problem text={text()} />
            <If when={!state().loaded}>
              <Button label="Try again" onPress={() => pane.act((lease) => SettingsEmail.reload(lease))} />
            </If>
          </View>
        )}
      </If>
      <If when={state().introducing}>
        {(label) => (
          <View class="flex-row">
            <Button
              label={label()}
              disabled={state().busy}
              onPress={() => pane.act((lease) => SettingsEmail.introduce(lease))}
            />
          </View>
        )}
      </If>
      <If when={!state().loaded && !state().problem}>
        <Note text="Loading email accounts…" />
      </If>
    </View>
  );
}

/** The add form. What the owner types stays here and goes with it. */
function AddForm(props: { pane: Pane; form: InboxForm; onDirty: (dirty: boolean) => void }) {
  const form = () => props.form;
  const address = signal("");
  const password = signal("");
  const username = signal("");
  const imapHost = signal("");
  const imapPort = signal("993");
  const smtpHost = signal("");
  const smtpPort = signal("465");
  const bot = signal<string | null>(untracked(() => props.form.initialBot ?? null));
  effect(() =>
    props.onDirty([address(), password(), username(), imapHost(), smtpHost()].some((v) => v.trim().length > 0)),
  );
  cleanup(() => props.onDirty(false));
  const busy = () => !form().canSubmit && !!form().waiting;
  const connect = () =>
    props.pane.act((lease) =>
      SettingsEmail.connect(lease, {
        address: address(),
        password: password(),
        username: username(),
        imapHost: imapHost(),
        imapPort: imapPort(),
        smtpHost: smtpHost(),
        smtpPort: smtpPort(),
        bot: bot(),
      }).then(
        (url) => {
          password.set("");
          if (url) openUrl(url).catch(() => {});
        },
        () => {},
      ),
    );
  const cancel = () => props.pane.act((lease) => SettingsEmail.cancel(lease));
  return (
    <View class="gap-4 rounded-(--radius-lg) border border-border p-4">
      <Text class="text-base leading-[22px] font-semibold text-foreground">Add email account</Text>
      <If
        when={form().waiting}
        else={
          <>
            <View class="flex-row rounded-(--radius) bg-secondary p-0.5">
              {form().providers.map((provider) => (
                <BaseButton
                  onPress={() => props.pane.act((lease) => SettingsEmail.choose(lease, provider.id))}
                  accessibilityLabel={provider.label}
                  accessibilityState={{ selected: provider.chosen }}
                  class={`h-7 flex-1 cursor-pointer items-center justify-center rounded-(--radius) ${
                    provider.chosen ? "bg-background shadow-sm" : "hover:bg-hover"
                  }`}
                >
                  <Text class={`text-[13px] ${provider.chosen ? "font-medium text-foreground" : "text-muted-foreground"}`}>
                    {provider.label}
                  </Text>
                </BaseButton>
              ))}
            </View>
            <If when={form().asksAddress}>
              <Field label="Email address" value={address()} onChange={address.set} placeholder="you@example.com" />
            </If>
            <If when={form().signInNote}>{(note) => <Note text={note()} />}</If>
            <If when={form().asksPassword}>
              <Field label="App password" value={password()} onChange={password.set} placeholder="App password" masked />
              <Note text="Use an app password from your email provider. Credentials stay encrypted on the server and never enter chat." />
            </If>
            <If when={form().asksServers}>
              <Field label="Username" value={username()} onChange={username.set} placeholder="Same as email address" />
              <View class="flex-row gap-3">
                <View class="flex-1">
                  <Field label="IMAP server" value={imapHost()} onChange={imapHost.set} placeholder="imap.example.com" />
                </View>
                <View class="w-[120px]">
                  <Field label="IMAP port" value={imapPort()} onChange={imapPort.set} placeholder="993" />
                </View>
              </View>
              <View class="flex-row gap-3">
                <View class="flex-1">
                  <Field label="SMTP server" value={smtpHost()} onChange={smtpHost.set} placeholder="smtp.example.com" />
                </View>
                <View class="w-[120px]">
                  <Field label="SMTP port" value={smtpPort()} onChange={smtpPort.set} placeholder="465 or 587" />
                </View>
              </View>
              <Note text="TLS is required. Ports 143 and 587 use STARTTLS; other ports use implicit TLS." />
            </If>
            <View class="gap-1.5">
              <View class="flex-row items-center gap-2">
                <Text class="text-sm font-medium text-foreground">Ask a bot to help</Text>
                <View class="rounded-[4px] bg-secondary px-1.5">
                  <Text class="text-xs font-medium text-muted-foreground">Optional</Text>
                </View>
              </View>
              <Select
                items={form().bots.map((b) => ({ value: b.id ?? "", title: b.name }))}
                value={bot() ?? ""}
                onChange={({ value }) => bot.set(value === "" ? null : value)}
                accessibilityLabel="Email bot"
                offset={4}
                popupClass={`rounded-(--radius-lg) border border-border bg-popover p-1 ${popupShadow("shadow-md")}`}
                itemClass="cursor-pointer rounded-(--radius) px-2 py-1.5 text-[13px] text-popover-foreground focus:bg-hover"
                trigger={
                  <View class="h-8 w-[320px] cursor-pointer flex-row items-center justify-between rounded-(--radius) border border-input bg-background px-2.5 hover:bg-hover">
                    <Text class="text-[13px] text-foreground">
                      {form().bots.find((b) => (b.id ?? null) === bot())?.name ?? "No bot for now"}
                    </Text>
                    <Icon name="chevron-down" tone="muted" size="xs" />
                  </View>
                }
              />
              <Note text="The bot will ask what this inbox is for and whether you want a first triage. All your other bots can still use it when asked." />
            </View>
            <View class="flex-row justify-end">
              <Button label={form().submitLabel} variant="primary" disabled={!form().canSubmit} onPress={connect} />
            </View>
          </>
        }
      >
        {(waiting) => (
          <View class="gap-3">
            <Text class="text-[13px] text-foreground">{waiting()}</Text>
            <View class="flex-row gap-2">
              <If when={form().signInUrl}>
                {(url) => <Button label="Open sign-in page" onPress={() => openUrl(url()).catch(() => {})} />}
              </If>
              <Button label="Cancel" variant="ghost" disabled={busy() && !form().signInUrl} onPress={cancel} />
            </View>
          </View>
        )}
      </If>
    </View>
  );
}

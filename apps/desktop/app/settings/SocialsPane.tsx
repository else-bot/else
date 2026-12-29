// Settings → Socials: the Telegram and Discord bots and the personal
// WhatsApp this server is connected to. Add a bot by its token, replace a
// token or pair WhatsApp again with a code, pause, disconnect. The token
// stays in this view and goes once it was sent.
import { cleanup, effect, openUrl, signal, Text, View } from "nsh";
import { QrCode, SettingsSocials, type SocialForm, type SocialRow, type SocialsState } from "else-native";
import { type Scope, useScope } from "else-native/scope";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import type { IconName } from "../ui/Icon";
import { Note } from "../ui/Text";
import { GroupedList, ListRow, Outcome, PageHeading } from "./Kit";
import type { PaneProps } from "./sections";

const LOADING: SocialsState = {
  loaded: false,
  rows: [],
  providers: [],
  form: null,
  confirming: null,
  busy: false,
  notice: null,
  problem: null,
};

type Pane = Scope<number, SocialsState>;

function icon(provider: string): IconName {
  return provider === "telegram" ? "send" : "message-square";
}

export function SocialsPane(props: PaneProps) {
  const pane: Pane = useScope(
    () => SettingsSocials.open(),
    (lease) => SettingsSocials.state(lease),
    (lease) => SettingsSocials.close(lease),
    LOADING,
  );
  const state = () => pane.state();
  return (
    <View class="flex-1 gap-3" testID="socials-pane">
      <If when={!state().form}>
        <PageHeading
          title="Socials"
          description="Connect Telegram and Discord bots, or your personal WhatsApp, for any of your bots to use."
          actions={
            <Button
              label="Refresh"
              icon="refresh-cw"
              size="sm"
              disabled={state().busy}
              onPress={() => pane.act((lease) => SettingsSocials.refresh(lease))}
            />
          }
        />
        <If when={state().rows.length > 0}>
          <View class="mt-3">
            <GroupedList>
              {state().rows.map((row) => (
                <Connection pane={pane} row={row} busy={state().busy} confirming={state().confirming === row.id} />
              ))}
            </GroupedList>
          </View>
        </If>
        <View class="mt-3">
          <GroupedList>
            {state().providers.map((provider) => (
              <ListRow
                icon={icon(provider.id)}
                title={provider.label}
                detail={provider.description}
                trailing={
                  provider.action ? (
                    <View class="w-[120px]">
                      <Button
                        label={provider.action}
                        size="sm"
                        grow
                        disabled={state().busy}
                        onPress={() => pane.act((lease) => SettingsSocials.add(lease, provider.id))}
                      />
                    </View>
                  ) : undefined
                }
              />
            ))}
          </GroupedList>
        </View>
      </If>
      <If when={state().busy}>
        <Note text="Updating connection…" />
      </If>
      <Outcome notice={state().notice} problem={pane.failed() ?? state().problem} />
      <If when={!state().loaded && !state().problem}>
        <Note text="Loading connections…" />
      </If>
      <If when={state().form}>
        {(form) => <FormView pane={pane} form={form()} busy={state().busy} onDirty={props.onDirty} />}
      </If>
    </View>
  );
}

function Connection(props: { pane: Pane; row: SocialRow; busy: boolean; confirming: boolean }) {
  const row = () => props.row;
  const act = (run: (lease: number) => unknown) => props.pane.act(run);
  return (
    <View>
      <ListRow
        icon={icon(row().provider)}
        title={row().title}
        detail={row().detail}
        trailing={
          <>
            <Button
              label={row().pauseLabel}
              size="sm"
              disabled={props.busy}
              onPress={() => act((lease) => SettingsSocials.toggleActive(lease, row().id))}
            />
            <Button
              label={row().replaceLabel}
              size="sm"
              disabled={props.busy}
              onPress={() => act((lease) => SettingsSocials.replace(lease, row().id))}
            />
            <Button
              label="Disconnect"
              size="sm"
              disabled={props.busy}
              onPress={() => act((lease) => SettingsSocials.confirmDisconnect(lease, row().id))}
            />
          </>
        }
      />
      <If when={row().warnings.length > 0 || props.confirming}>
        <View class="gap-3 px-4 pb-3">
          {row().warnings.map((warning) => (
            <Text class="text-[13px] text-destructive">{warning}</Text>
          ))}
          <If when={props.confirming}>
            <Text class="text-[13px] text-foreground">Disconnect this account? All bots will lose this connection.</Text>
            <View class="flex-row gap-2">
              <Button
                label="Keep connected"
                size="sm"
                disabled={props.busy}
                onPress={() => act((lease) => SettingsSocials.confirmDisconnect(lease, null))}
              />
              <Button
                label="Disconnect account"
                variant="destructive"
                disabled={props.busy}
                onPress={() => act((lease) => SettingsSocials.disconnect(lease, row().id))}
              />
            </View>
          </If>
        </View>
      </If>
    </View>
  );
}

function FormView(props: { pane: Pane; form: SocialForm; busy: boolean; onDirty: (dirty: boolean) => void }) {
  const form = () => props.form;
  const cancel = () => props.pane.act((lease) => SettingsSocials.cancel(lease));
  return (
    <View class="gap-3 rounded-(--radius-lg) border border-border p-4">
      <Text class="text-[13px] font-semibold text-foreground">{form().title}</Text>
      <Note text={form().help} />
      <If when={form().pairing} else={<TokenEntry pane={props.pane} form={form()} busy={props.busy} onDirty={props.onDirty} />}>
        {(pairing) => (
          <View class="items-start gap-3">
            <If when={pairing().code} else={<Text class="text-[13px] text-foreground">{pairing().message}</Text>}>
              {(code) => (
                <View class="gap-3">
                  <QrCode code={code()} size={220} />
                  <Note text={pairing().message} />
                </View>
              )}
            </If>
            <View class="flex-row gap-2">
              <If when={pairing().state === "expired" || pairing().state === "failed"}>
                <Button
                  label="Show a new code"
                  icon="refresh-cw"
                  onPress={() => props.pane.act((lease) => SettingsSocials.newCode(lease))}
                />
              </If>
              <Button
                label={pairing().state === "paired" ? "Done" : "Cancel"}
                variant={pairing().state === "paired" ? "primary" : "secondary"}
                onPress={cancel}
              />
            </View>
          </View>
        )}
      </If>
    </View>
  );
}

/** The bot token field. The token stays here and goes with the form. */
function TokenEntry(props: { pane: Pane; form: SocialForm; busy: boolean; onDirty: (dirty: boolean) => void }) {
  const token = signal("");
  effect(() => props.onDirty(token().length > 0));
  cleanup(() => props.onDirty(false));
  const submit = () => props.pane.act((lease) => SettingsSocials.submit(lease, token()));
  return (
    <View class="gap-3">
      <Field
        label={props.form.tokenLabel}
        value={token()}
        onChange={token.set}
        onSubmit={submit}
        placeholder="Paste the bot token"
        masked
        autoFocus
      />
      <View class="flex-row items-center gap-2">
        <If when={props.form.portalLabel}>
          {(label) => (
            <Button
              label={label()}
              variant="ghost"
              size="sm"
              onPress={() => {
                const url = props.form.portalUrl;
                if (url) openUrl(url).catch(() => {});
              }}
            />
          )}
        </If>
        <View class="flex-1" />
        <Button
          label="Cancel"
          variant="ghost"
          disabled={props.busy}
          onPress={() => props.pane.act((lease) => SettingsSocials.cancel(lease))}
        />
        <Button label={props.busy ? "Connecting…" : props.form.submitLabel} variant="primary" disabled={props.busy} onPress={submit} />
      </View>
    </View>
  );
}

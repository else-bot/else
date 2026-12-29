// An approval card, as the GPUI card draws it: what the bot wants to do and
// on what, who a deletion removes or the files it would open, the exact
// command (its first lines until "Show all"), how long the approval lasts,
// and Deny or the button named after the chosen scope. Its words and
// choices are Rust's (`ApprovalCard`); this draws them.
import { Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { type ApprovalCard as Approval, type AskItem, BotAvatar, Cards, type ScopeItem } from "else-native";
import { Button } from "../ui/Button";
import { Icon, type IconName } from "../ui/Icon";
import { alertProblem } from "../ui/Dialog";
import { CardContext, Failure, Frame, Heading, Note } from "./CardParts";

export function ApprovalCard(props: { bot: string; ask: AskItem }) {
  const ask = () => props.ask;
  const card = (): Approval => ask().question!.approvalCard!;
  const locked = () => ask().busy;
  const answer = (choice: string) => Cards.answerQuestion(props.bot, ask().key, [choice]);
  const shown = () => (card().preview && !card().expanded ? card().preview! : card().context);
  return (
    <Frame>
      <Heading
        icon={card().icon as IconName}
        title={ask().title}
        source={card().source}
        tag={card().hardToUndo ? "Hard to undo" : undefined}
      />
      <If when={card().deletion}>
        {(deletion) => (
          <View class="flex-row items-center gap-2.5">
            <BotAvatar shape={deletion().avatarShape} color={deletion().avatarColor} size={28} />
            <View class="flex-1">
              <Text class="text-sm font-medium text-foreground">{deletion().name}</Text>
              <If when={deletion().detail}>{(detail) => <Note text={detail()} />}</If>
            </View>
          </View>
        )}
      </If>
      <If when={card().mail}>
        {(mail) => (
          <View class="gap-1.5">
            <Note text={mail().origin} />
            {mail().files.map((file) => (
              <View class="flex-row items-center gap-2.5 rounded-(--radius) border border-border px-3 py-2">
                <Icon name="file-text" tone="muted" size="md" />
                <Text class="flex-1 truncate text-sm text-foreground">{file.name}</Text>
                <Note text={file.detail} />
              </View>
            ))}
          </View>
        )}
      </If>
      <If when={shown()}>{(context) => <CardContext context={context()} />}</If>
      <If when={card().preview}>
        <BaseButton
          onPress={() => Cards.toggleQuestionDetails(props.bot, ask().key).catch(alertProblem("Couldn't show the command"))}
          accessibilityLabel={card().expanded ? "Hide the rest of the command" : "Show the whole command"}
          class="cursor-pointer flex-row items-center gap-1.5 self-start rounded-(--radius) py-0.5 hover:bg-hover"
        >
          <Icon name={card().expanded ? "chevron-down" : "chevron-right"} tone="muted" size="xs" />
          <Text class="text-xs text-muted-foreground">{card().expanded ? "Show less" : "Show all"}</Text>
        </BaseButton>
      </If>
      <If when={card().scopes.length > 1}>
        <View class="gap-2">
          {/* Kept by id: a new card state keeps each row. */}
          <Each of={card().scopes} key={(scope) => scope.id}>
            {(scope) => (
              <ScopeRow
                scope={scope()}
                on={card().selected === scope().id}
                enabled={!locked()}
                onPress={() =>
                  Cards.chooseApprovalScope(props.bot, ask().key, scope().id).catch(alertProblem("Couldn't choose it"))
                }
              />
            )}
          </Each>
        </View>
      </If>
      <Failure ask={ask()} />
      <View class="gap-3 pt-1">
        <Note text={card().note} />
        <View class="flex-row flex-wrap justify-end gap-2">
          <If when={card().deny}>
            {(deny) => <Button label={deny()} size="sm" disabled={locked()} onPress={() => answer("deny")} />}
          </If>
          <If when={card().approve}>
            {(approve) => (
              <Button
                label={approve()}
                size="sm"
                variant="primary"
                disabled={locked()}
                accessibilityLabel={card().approveLabel}
                onPress={() => answer(card().selected!)}
              />
            )}
          </If>
        </View>
      </View>
    </Frame>
  );
}

/** One way the approval can last: a radio row with what it covers. */
function ScopeRow(props: { scope: ScopeItem; on: boolean; enabled: boolean; onPress: () => void }) {
  const said = () => (props.scope.detail ? `${props.scope.title}. ${props.scope.detail}` : props.scope.title);
  return (
    <BaseButton
      onPress={props.onPress}
      disabled={!props.enabled}
      accessibilityLabel={said()}
      accessibilityState={{ checked: props.on }}
      class={`min-h-11 flex-row items-center gap-2.5 rounded-(--radius) border px-3 py-2 disabled:opacity-45 ${
        props.on ? "border-primary/50 bg-primary/8" : `border-border ${props.enabled ? "hover:bg-muted/50" : ""}`
      } ${props.enabled ? "cursor-pointer" : ""}`}
    >
      <View
        class={`size-4 items-center justify-center rounded-full border ${props.on ? "border-primary" : "border-input"}`}
      >
        <If when={props.on}>
          <View class="size-2 rounded-full bg-primary" />
        </If>
      </View>
      <View class="flex-1 gap-0.5">
        <Text class="text-sm text-foreground">{props.scope.title}</Text>
        <If when={props.scope.detail}>{(detail) => <Note text={detail()} />}</If>
      </View>
    </BaseButton>
  );
}

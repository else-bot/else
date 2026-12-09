// The bar above the composer while a bot waits for the owner to take over
// its computer: what it asked, Take over (Primary+Shift+T) and Not now.
// Once taken, Open screen and Hand back, which lets its turn go on.
import { cleanup, keymap, Text, View } from "nsh";
import { decline, handBack, takeOver, useHandoff } from "../computer";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";

const SHORTCUT = "mod+shift+t";

export function HandoffBar(props: { bot: string; name: string }) {
  const bot = props.bot;
  const handoff = useHandoff(bot);
  const unbind = keymap.bind(SHORTCUT, () => {
    const open = handoff();
    if (open) takeOver(bot, open);
  });
  cleanup(unbind);
  return (
    <If when={handoff()}>
      {(open) => (
        <View
          class="mx-4 mb-2 flex-row items-center gap-3 rounded-(--radius) bg-warning/12 px-3 py-2"
          testID="handoff-bar"
        >
          <Icon name="laptop" tone="warning" size="sm" />
          <View class="min-w-0 flex-1">
            <Text class="line-clamp-1 text-sm font-semibold text-foreground">
              {open().taken ? `You have ${props.name}'s computer` : `${props.name} is waiting on you`}
            </Text>
            <Text class="line-clamp-2 text-xs text-muted-foreground">
              {open().reason}
            </Text>
          </View>
          <Button
            label={open().taken ? "Open screen" : "Take over"}
            variant={open().taken ? "ghost" : "primary"}
            size="sm"
            shortcut={SHORTCUT}
            onPress={() => takeOver(bot, open())}
            testID="take-over"
          />
          <If
            when={open().taken}
            else={<Button label="Not now" variant="ghost" size="sm" onPress={() => decline(bot, open())} />}
          >
            <Button label="Hand back" variant="primary" size="sm" onPress={() => handBack(bot, open())} />
          </If>
        </View>
      )}
    </If>
  );
}

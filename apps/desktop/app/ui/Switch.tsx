// A labelled switch: the label on the left, the track on the right.
import { Text, View } from "nsh";
import { Switch as BaseSwitch } from "nsh/base";

export function Switch(props: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <BaseSwitch
      checked={props.checked}
      disabled={props.disabled}
      onChange={({ checked }) => props.onChange(checked)}
      accessibilityLabel={props.label}
      class={`flex-row-reverse items-center gap-3 disabled:opacity-50 ${props.disabled ? "" : "cursor-pointer"}`}
      trackClass="h-[18px] w-8 rounded-full bg-switch-off p-0.5 transition-colors checked:bg-primary"
      thumbClass="size-3.5 rounded-full bg-thumb shadow-sm transition-transform checked:translate-x-3.5"
    >
      <View class="flex-1">
        <Text class="text-[13px] text-foreground">{props.label}</Text>
      </View>
    </BaseSwitch>
  );
}

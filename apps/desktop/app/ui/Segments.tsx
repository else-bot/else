// A segmented switch on `nsh/base`'s Tabs: a track with a pill under the
// chosen segment that slides to the next one, as the GPUI desktop's
// `segment_track` draws it. One of a few views or modes.
import { Text } from "nsh";
import { Tab, Tabs } from "nsh/base";
import { Icon, type IconName } from "./Icon";

export interface Segment<T extends string> {
  value: T;
  label: string;
  icon?: IconName;
  testID?: string;
}

export function Segments<T extends string>(props: {
  /** What screen readers call the switch. */
  label: string;
  items: Segment<T>[];
  value: T;
  onChange: (value: T) => void;
  disabled?: boolean;
  /** Segments share the row's width. */
  grow?: boolean;
}) {
  return (
    <Tabs
      orientation="horizontal"
      accessibilityLabel={props.label}
      class={`flex-row rounded-(--radius) bg-secondary p-0.5 ${props.grow ? "self-stretch" : "self-start"}`}
      indicatorClass="inset-y-0.5 rounded-[6px] bg-background shadow-sm"
    >
      {props.items.map((item) => (
        <Tab
          selected={item.value === props.value}
          disabled={props.disabled}
          testID={item.testID}
          accessibilityLabel={item.label}
          onPress={() => {
            if (item.value !== props.value) props.onChange(item.value);
          }}
          class={`h-7 flex-row items-center justify-center gap-1.5 px-3 disabled:opacity-50 ${props.grow ? "flex-1" : ""} ${
            props.disabled ? "" : "cursor-pointer"
          }`}
        >
          <If when={item.icon}>
            {(name) => <Icon name={name()} tone={item.value === props.value ? "foreground" : "muted"} size="sm" />}
          </If>
          <Text
            class={`text-[12px] font-medium ${item.value === props.value ? "text-foreground" : "text-muted-foreground"}`}
          >
            {item.label}
          </Text>
        </Tab>
      ))}
    </Tabs>
  );
}

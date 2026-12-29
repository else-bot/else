// A picker on `nsh/base`'s Select: a field-sized trigger with the chosen
// title (or the placeholder) and a chevron, and a popup list that
// searches, as the GPUI desktop's searchable select.
import { Text, View } from "nsh";
import { Select as BaseSelect } from "nsh/base";
import { Icon } from "./Icon";
import { popupShadow } from "./popup";

export function Select(props: {
  label: string;
  value: string | null;
  placeholder: string;
  items: { value: string; title: string }[];
  onChange: (value: string) => void;
  disabled?: boolean;
  testID?: string;
}) {
  const chosen = () => props.items.find((item) => item.value === props.value)?.title ?? null;
  return (
    <BaseSelect
      accessibilityLabel={props.label}
      value={props.value}
      placeholder={props.placeholder}
      items={props.items}
      searchable
      disabled={props.disabled}
      onChange={(e) => {
        if (e.value !== null) props.onChange(e.value);
      }}
      trigger={
        <View
          testID={props.testID}
          class={`h-8 flex-row items-center gap-2 rounded-(--radius) border border-input bg-background px-2.5 ${
            props.disabled ? "opacity-50" : "cursor-pointer hover:bg-hover"
          }`}
        >
          <Text class={`line-clamp-1 flex-1 text-[13px] ${chosen() ? "text-foreground" : "text-muted-foreground"}`}>
            {chosen() ?? props.placeholder}
          </Text>
          <Icon name="chevron-down" tone="muted" size="xs" />
        </View>
      }
      // NSH sizes the popup to its longest item; a cap keeps a long title
      // from widening it across the window.
      popupClass={`max-h-72 min-w-[220px] max-w-[360px] rounded-(--radius) border border-border bg-popover p-1 ${popupShadow("shadow-lg")}`}
      searchClass="mb-1 h-7 rounded-(--radius) border border-input bg-background px-2 text-[13px] text-foreground"
      itemClass="cursor-pointer rounded-[6px] px-2 py-1.5 text-[13px] text-popover-foreground hover:bg-hover selected:bg-selected"
    />
  );
}

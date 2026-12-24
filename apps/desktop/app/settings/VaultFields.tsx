// The Vault editor's fields: a name and a masked value per row, Remove
// field on each and Add field below. Rows are keyed, so a keystroke
// rebuilds no field and the one typed in keeps the focus.
import { type Signal, View } from "nsh";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";

/** One field being edited; `key` stays with it as it changes. */
export type VaultField = { key: number; name: string; value: string; stored: boolean };

export function VaultFields(props: { rows: Signal<VaultField[]>; onAdd: () => void }) {
  const edit = (key: number, change: Partial<VaultField>) =>
    props.rows.update((now) => now.map((r) => (r.key === key ? { ...r, ...change } : r)));
  return (
    <View class="gap-2">
      <Each of={props.rows()} key={(row) => row.key}>
        {(row) => (
          <View class="flex-row items-end gap-2">
            <View class="w-[180px]">
              <Field
                label="Field name"
                value={row().name}
                onChange={(value) => edit(row().key, { name: value })}
                placeholder="FIELD_NAME"
                mono
              />
            </View>
            <View class="flex-1">
              <Field
                label={`${row().name || "Field"} value`}
                value={row().value}
                onChange={(value) => edit(row().key, { value })}
                placeholder={row().stored ? "Leave blank to keep saved value" : "Paste or type the value"}
                masked
              />
            </View>
            <Button
              label="Remove field"
              size="sm"
              variant="ghost"
              disabled={props.rows().length <= 1}
              onPress={() => props.rows.update((now) => now.filter((r) => r.key !== row().key))}
            />
          </View>
        )}
      </Each>
      <View class="flex-row">
        <Button label="Add field" icon="plus" size="sm" variant="ghost" onPress={props.onAdd} />
      </View>
    </View>
  );
}

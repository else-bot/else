// The Vault editor's fields on a fixture, for `VaultFields.test.tsx`: two
// rows, and what they hold as text.
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { type VaultField, VaultFields } from "./VaultFields";

let next = 0;
const rows = signal<VaultField[]>([
  { key: next++, name: "USERNAME", value: "", stored: true },
  { key: next++, name: "PASSWORD", value: "", stored: true },
]);

mount(() => (
  <Window id="main" title="Vault fields" defaultSize={{ width: 640, height: 480 }}>
    <View class="gap-4 p-4">
      <VaultFields rows={rows} onAdd={() => rows.update((now) => [...now, { key: next++, name: "", value: "", stored: false }])} />
      <Text>{`held ${rows()
        .map((row) => `${row.name}=${row.value}`)
        .join(",")}`}</Text>
    </View>
  </Window>
));

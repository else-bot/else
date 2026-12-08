// A screen not moved to TSX yet (`src/ui` has the shipped one).
import { Text, View } from "nsh";
import { NavPage } from "nsh/base";

export function Soon(props: { title: string }) {
  return (
    <NavPage title={props.title}>
      <View class="flex-1 items-center justify-center bg-chat px-6">
        <Text class="text-center text-[15px] text-muted-foreground">This screen moves to TSX next.</Text>
      </View>
    </NavPage>
  );
}

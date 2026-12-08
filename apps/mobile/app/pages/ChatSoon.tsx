// A bot's chat, until the chat screen moves to TSX (`src/ui/chat.rs` is
// the shipped one): the TSX app is run with `nsh run App.tsx` meanwhile.
import { Text, View } from "nsh";
import { NavPage } from "nsh/base";

export function ChatSoon(props: { title: string }) {
  return (
    <NavPage title={props.title}>
      <View class="flex-1 items-center justify-center bg-chat px-6">
        <Text class="text-center text-[15px] text-muted-foreground">
          The chat screen moves to TSX next. Use the shipped app for chats meanwhile.
        </Text>
      </View>
    </NavPage>
  );
}

// A row with swipe actions and a message that a drag replies to, for
// `Swipe.test.tsx`: what each did shows as a line of text.
import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { SwipeRow, ToReply } from "./Swipe";

const done = signal<string[]>([]);
const note = (what: string) => done.set([...done(), what]);

mount(() => (
  <Window id="main" title="Swipe" defaultSize={{ width: 402, height: 874 }}>
    {() => (
      <View class="flex-1 bg-background pt-20">
        <SwipeRow
          label="Row"
          leading={[{ id: "read", label: "Read", tint: "#2b88fb" }]}
          trailing={[
            { id: "delete", label: "Delete", tint: "#ff3b30" },
            { id: "mute", label: "Mute", tint: "#5856d6" },
          ]}
          onPress={() => note("opened")}
          onAction={(id) => note(`ran ${id}`)}
          resetKey="row"
        >
          <Text class="p-4 text-foreground">A row</Text>
        </SwipeRow>
        <ToReply onReply={() => note("replied")}>
          <Text accessibilityLabel="Message" class="p-4 text-foreground">A message</Text>
        </ToReply>
        <Text accessibilityLabel="Done">{done().join(", ")}</Text>
      </View>
    )}
  </Window>
));

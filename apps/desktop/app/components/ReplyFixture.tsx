// A reply with code blocks, for `Lines.test.tsx`: Finish ends its stream.
import { mount, signal, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Window } from "nsh/desktop";
import { ReplyText } from "./Lines";

const streaming = signal(true);
const markdown = "Run it:\n\n```rust\nfn main() {}\n```\n";

mount(() => (
  <Window id="main" title="Reply" defaultSize={{ width: 640, height: 480 }}>
    {() => (
      <View class="flex-1 gap-4 bg-background p-6">
        <ReplyText markdown={markdown} streaming={streaming()} class="w-full text-sm text-foreground" />
        <BaseButton accessibilityLabel="Finish" onPress={() => streaming.set(false)} class="cursor-pointer p-2" />
      </View>
    )}
  </Window>
));

// A choice card, a secret card, a question's receipt and a draft's, for `AskCard.test.tsx`: Tick sends the card
// again as a live update does, with new objects of the same choices.
import { mount, signal, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Window } from "nsh/desktop";
import type { AskItem, ChatLine } from "else-native";
import { Line } from "../components/Lines";
import { AskCard } from "./AskCard";
import { DraftReceipt } from "./DraftReceipt";

const ask = (tick: number): AskItem =>
  ({
    kind: "question",
    id: "q1",
    key: "question:q1",
    eyebrow: "QUESTION",
    title: `Which format? (${tick})`,
    busy: false,
    accepted: false,
    saves: 0,
    question: {
      context: null,
      contextMarkdown: null,
      choices: [
        { id: "a", label: "Plain text", fill: "plain", letter: "A" },
        { id: "b", label: "HTML digest", fill: "plain", letter: "B" },
      ],
      multiple: false,
      approval: false,
      writeIn: { letter: "C", placeholder: "Type your own answer" },
      hint: "Choose an answer or type your own. Sending a new message skips this.",
      approvalCard: null,
    },
  }) as unknown as AskItem;

const secret = {
  kind: "secret",
  id: "s1",
  key: "secret:s1",
  eyebrow: "NEEDS A SECRET",
  title: "DEPLOY_KEY",
  busy: false,
  accepted: false,
  saves: 0,
  secret: {
    reason: "To push the release",
    detail: null,
    site: null,
    env: ["DEPLOY_KEY"],
    heading: "Save DEPLOY_KEY",
    description: "",
    website: "github.com",
    about: "Saved in the Vault as DEPLOY_KEY for every bot on this server.",
  },
} as unknown as AskItem;

/** A settled question's line, a new object at each update of the chat. */
const settled = (tick: number): ChatLine =>
  ({
    kind: "note",
    key: "n1",
    id: "n1",
    text: `Settled (${tick})`,
    receipt: {
      done: true,
      title: "Run the backup?",
      outcome: "Approved once.",
      marker: null,
      context: { text: "restic backup /srv", markdown: null },
    },
  }) as unknown as ChatLine;

const tick = signal(0);

mount(() => (
  <Window id="main" title="Cards" defaultSize={{ width: 640, height: 1200 }}>
    {() => (
      <View class="flex-1 gap-4 bg-background p-6">
        <AskCard bot="00000000-0000-0000-0000-000000000000" ask={ask(tick())} />
        <AskCard bot="00000000-0000-0000-0000-000000000000" ask={secret} />
        <BaseButton accessibilityLabel="Tick" onPress={() => tick.set(tick() + 1)} class="cursor-pointer p-2" />
        <Line bot="00000000-0000-0000-0000-000000000000" line={settled(tick())} />
        <DraftReceipt
          bot="00000000-0000-0000-0000-000000000000"
          receipt={{
            id: "00000000-0000-0000-0000-000000000001",
            title: "Telegram",
            status: "Not sure it was sent",
            audience: "Family",
            tone: "warning",
            sent: false,
            email: false,
            files: [],
            readable: true,
            subject: null,
            fields: [{ label: "Chat", value: "Family" }],
            body: "Home at six",
            approvesAlways: null,
            detail: "The send timed out.",
            advice: "Check whether it arrived before asking the bot to retry.",
          }}
        />
      </View>
    )}
  </Window>
));

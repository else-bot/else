// Placeholder until this card moves to TSX.
import { Text } from "nsh";
import type { AskItem } from "else-native";
import { Eyebrow, Frame, Title } from "./AskCard";

export function ConnectionCard(props: { bot: string; ask: AskItem }) {
  return (
    <Frame>
      <Eyebrow label={props.ask.eyebrow} />
      <Title text={props.ask.title} />
      <Text class="text-[15px] text-muted-foreground">Settle this one in the shipped app for now.</Text>
    </Frame>
  );
}

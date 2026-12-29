// Find's marks in the transcript, as the GPUI app paints them: every match
// of the search softly, the one the field moved to strongly. The find bar
// shares what it found while it shows; each message reads its own matches
// from it, matched as the server counts them (`Search.matches`).
import { type Accessor, computed, signal } from "nsh";
import { TextView, type TextViewRange } from "nsh/base";
import { type FindView, Search } from "else-native";

/** The open find bar's bot and what it shows. */
const shown = signal<{ bot: string; view: Accessor<FindView> } | null>(null);

/** Shares `view`, the find bar of `bot`, until the returned function is called. */
export function shareFind(bot: string, view: Accessor<FindView>): () => void {
  const entry = { bot, view };
  shown.set(entry);
  return () => {
    if (shown() === entry) shown.set(null);
  };
}

/** One message's matches, and which of them is the one the field moved to. */
export type Marks = { ranges: TextViewRange[]; current: number | null };

const NONE: Marks = { ranges: [], current: null };

const NO_RANGES: TextViewRange[] = [];

/** The matches in message `item` of `bot`, whose plain text is `text`
 * (read only while a search matched). Stepping through the matches moves
 * the current one without matching the text again. */
export function marksIn(bot: string, item: () => string, text: () => string): Accessor<Marks> {
  const query = computed(() => {
    const find = shown();
    return find && find.bot === bot ? (find.view().query ?? null) : null;
  });
  const ranges = computed(() => {
    const searched = query();
    return searched ? Search.matches(searched, text()) : NO_RANGES;
  });
  const fromEnd = computed(() => {
    const find = shown();
    const target = find && find.bot === bot ? find.view().target : null;
    return target && target.item === item() ? target.fromEnd : null;
  });
  return computed(() => {
    const all = ranges();
    if (all.length === 0) return NONE;
    // The server counts a message's matches from its end, newest first.
    const back = fromEnd();
    const at = back === null ? -1 : all.length - 1 - back;
    return { ranges: all, current: at >= 0 ? at : null };
  });
}

/** A reply's text as its text view lays it out, which the marks index. */
export const plainText = (markdown: string) => TextView.plainText(TextView.parse(markdown));

/** `pieces` cut at `marks`' ranges: each part says whether it is a match
 * (1) or the current match (2). Offsets are the joined text's. */
export function cutAtMarks<P extends { text: string }>(pieces: P[], marks: Marks): (P & { mark: 0 | 1 | 2 })[] {
  if (marks.ranges.length === 0) return pieces.map((piece) => ({ ...piece, mark: 0 }));
  const out: (P & { mark: 0 | 1 | 2 })[] = [];
  let offset = 0;
  for (const piece of pieces) {
    const end = offset + piece.text.length;
    let at = offset;
    while (at < end) {
      const index = marks.ranges.findIndex((range) => range.end > at && range.start < end);
      const range = index >= 0 ? marks.ranges[index] : null;
      if (!range || range.start >= end) {
        out.push({ ...piece, text: piece.text.slice(at - offset), mark: 0 });
        break;
      }
      if (range.start > at) out.push({ ...piece, text: piece.text.slice(at - offset, range.start - offset), mark: 0 });
      const stop = Math.min(range.end, end);
      const from = Math.max(range.start, at);
      out.push({ ...piece, text: piece.text.slice(from - offset, stop - offset), mark: index === marks.current ? 2 : 1 });
      at = stop;
    }
    offset = end;
  }
  return out;
}

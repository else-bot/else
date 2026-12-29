// Find's marks: where a search matches a message, and an owner message's
// pieces cut at its matches.
import { signal } from "nsh";
import { expect, test } from "nsh/test";
import { type FindView, Search } from "else-native";
import { cutAtMarks, marksIn, plainText, shareFind } from "./findMarks";

test("a match across a mention and plain text marks both parts, the current one strongly", () => {
  const pieces = [
    { text: "ask @Ana", mention: false },
    { text: "about the plan", mention: true },
  ];
  const marks = {
    ranges: [
      { start: 4, end: 11 },
      { start: 18, end: 22 },
    ],
    current: 1,
  };
  expect(cutAtMarks(pieces, marks)).toEqual([
    { text: "ask ", mention: false, mark: 0 },
    { text: "@Ana", mention: false, mark: 1 },
    { text: "abo", mention: true, mark: 1 },
    { text: "ut the ", mention: true, mark: 0 },
    { text: "plan", mention: true, mark: 2 },
  ]);
});

test("without matches the pieces stay whole", () => {
  expect(cutAtMarks([{ text: "hello" }], { ranges: [], current: null })).toEqual([{ text: "hello", mark: 0 }]);
});

test("a reply's matches index its laid-out text, not its Markdown", () => {
  expect(Search.matches("cafe", plainText("**Café** and [CAFE](https://cafe.example)"))).toEqual([
    { start: 0, end: 4 },
    { start: 9, end: 13 },
  ]);
});

test("the strong mark is the match the field counts, from the message's end", () => {
  const view = signal<FindView>({
    label: "1 of 3",
    canStep: true,
    query: "plan",
    target: { item: "m1", seq: 1, fromEnd: 0, step: 0 },
  });
  const stop = shareFind("bot", view);
  const marks = marksIn("bot", () => "m1", () => "plan A, plan B, plan C");
  const other = marksIn("bot", () => "m2", () => "the plan");
  const elsewhere = marksIn("other-bot", () => "m1", () => "plan");
  expect(marks().current).toBe(2);
  expect(other()).toEqual({ ranges: [{ start: 4, end: 8 }], current: null });
  expect(elsewhere().ranges).toEqual([]);
  view.set({ ...view(), label: "3 of 3", target: { item: "m1", seq: 1, fromEnd: 2, step: 2 } });
  expect(marks().current).toBe(0);
  stop();
  expect(marks().ranges).toEqual([]);
});

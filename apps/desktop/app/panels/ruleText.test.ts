// The rules dialog's line formatting, as GPUI reads it.
import { expect, test } from "nsh/test";
import { ruleSpans } from "./ruleText";

test("a short leading label reads bold and backticks mark code", () => {
  expect(ruleSpans("Deploys: run `make check` first")).toEqual([
    { text: "Deploys: ", style: "label" },
    { text: "run ", style: "plain" },
    { text: "make check", style: "code" },
    { text: " first", style: "plain" },
  ]);
});

test("a long or non-word prefix before a colon stays plain", () => {
  expect(ruleSpans("Every billing migration: needs a dry run")).toEqual([
    { text: "Every billing migration: needs a dry run", style: "plain" },
  ]);
  expect(ruleSpans("v2: ship it")).toEqual([{ text: "v2: ship it", style: "plain" }]);
});

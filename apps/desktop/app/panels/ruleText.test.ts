// The rules dialog's line formatting and the provider setup command, as
// GPUI reads them.
import { expect, test } from "nsh/test";
import { ruleSpans, setupCommand } from "./ruleText";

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

test("the setup command is the reason's first code span", () => {
  expect(setupCommand("Claude is not signed in. Run `claude login` on the server.")).toBe("claude login");
  expect(setupCommand("ELSE_CODEX_BIN (/nonexistent/codex) is not an executable file")).toBe(null);
  expect(setupCommand("Run `  ` first")).toBe(null);
});

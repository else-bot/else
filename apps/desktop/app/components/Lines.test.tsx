// A reply's code blocks, on a fixture.
import { expect, open, test } from "nsh/test";

const fixture = () => open("./ReplyFixture.tsx", { platform: "macos" });

test("a streaming reply's code block shows Copy without a hover", async () => {
  const app = await fixture();
  expect(app.shows("text:rust")).toBe(false);
  expect(app.viewStyle("label:Copy code")?.effectiveOpacity).toBe(1);
});

test("a finished reply's code block names its language beside Copy", async () => {
  const app = await fixture();
  await app.press("label:Finish");
  await app.waitFor("text:rust");
  expect(app.viewStyle("label:Copy code")?.effectiveOpacity).toBe(1);
  await app.press("label:Copy code");
  await app.waitFor("label:Copied");
});

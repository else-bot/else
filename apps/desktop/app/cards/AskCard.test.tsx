// The cards a bot waits on, on a fixture.
import { expect, open, test } from "nsh/test";

const fixture = () => open("./CardFixture.tsx", { platform: "macos" });

test("words typed in a choice card's own answer outlive an update of the card", async () => {
  const app = await fixture();
  await app.type("label:Your own answer", "Markdown, for Notion");
  await app.press("label:Tick");
  await app.waitFor("text:Which format? (1)");
  expect(app.value("label:Your own answer")).toBe("Markdown, for Notion");
  expect(app.shows("label:A. Plain text")).toBe(true);
  expect(app.shows("label:B. HTML digest")).toBe(true);
});

test("a settled card's receipt shows its context on a press", async () => {
  const app = await fixture();
  expect(app.shows("text:restic backup /srv")).toBe(false);
  await app.press("label:Run the backup? Approved once.");
  await app.waitFor("text:restic backup /srv");
});

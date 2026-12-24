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

test("a settled card's receipt shows its context on a press, and keeps it while the chat updates", async () => {
  const app = await fixture();
  expect(app.shows("text:restic backup /srv")).toBe(false);
  await app.press("label:Run the backup? Approved once.");
  await app.waitFor("text:restic backup /srv");
  await app.press("label:Tick");
  await app.waitFor("text:Which format? (1)");
  expect(app.shows("text:restic backup /srv")).toBe(true);
});

test("an uncertain draft's receipt says to check before retrying, and expands to its text", async () => {
  const app = await fixture();
  expect(app.shows("text:Check whether it arrived before asking the bot to retry.")).toBe(true);
  expect(app.shows("text:Home at six")).toBe(false);
  await app.press("label:Telegram Not sure it was sent Family");
  await app.waitFor("text:Home at six");
});

test("a pasted multi-line secret hides behind Replace, and Replace brings the field back", async () => {
  const app = await fixture();
  await app.paste("label:DEPLOY_KEY value", { text: "-----BEGIN-----\nabc\n" });
  await app.waitFor("text:Pasted 2 lines (20 bytes), hidden.");
  expect(app.shows("label:DEPLOY_KEY value")).toBe(false);
  await app.press("label:Replace");
  await app.waitFor("label:DEPLOY_KEY value");
  expect(app.value("label:DEPLOY_KEY value")).toBe("");
});

test("a secret refused before it was sent keeps its values to fix", async () => {
  const app = await fixture();
  await app.type("label:DEPLOY_KEY value", "s3cret");
  await app.press("label:Save and continue");
  await app.wait(300);
  expect(app.value("label:DEPLOY_KEY value")).toBe("s3cret");
});

test("About saving shows what saving does, and hides it again", async () => {
  const app = await fixture();
  await app.press("label:About saving credentials");
  await app.waitFor("text:Saved in the Vault as DEPLOY_KEY for every bot on this server.");
  await app.press("label:Hide details about saving credentials");
  expect(app.shows("text:Saved in the Vault as DEPLOY_KEY for every bot on this server.")).toBe(false);
});

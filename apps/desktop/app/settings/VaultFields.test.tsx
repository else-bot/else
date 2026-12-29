// The Vault editor's fields, on a fixture.
import { expect, open, test } from "nsh/test";

const fixture = () => open("./VaultFieldsFixture.tsx", { platform: "macos" });

test("a field keeps the focus while it is typed in: each key goes in", async () => {
  const app = await fixture();
  await app.type("label:PASSWORD value", "h");
  await app.waitFor("text:held USERNAME=,PASSWORD=h");
  // The keys after the first change reach the field still focused.
  await app.keyboard.press("u");
  await app.waitFor("text:held USERNAME=,PASSWORD=hu");
  await app.keyboard.press("n");
  await app.waitFor("text:held USERNAME=,PASSWORD=hun");
  expect(app.value("label:USERNAME value")).toBe("");
});

test("a field added below takes what is typed", async () => {
  const app = await fixture();
  await app.press("label:Add field");
  await app.type("label:Field value", "a");
  await app.keyboard.press("b");
  await app.waitFor("text:held USERNAME=,PASSWORD=,=ab");
});

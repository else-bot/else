// else-native's TSX exports, headless: the shared connect form's checks,
// and a saved server that opens at launch.
import { expect, open, test } from "nsh/test";

const KEY = "a".repeat(43);

test("the connect form refuses plain http to a public host", async () => {
  const app = await open("./App.tsx");
  await app.type("id:address", "http://192.168.1.4:7878");
  await app.type("id:key", KEY);
  await app.press("Connect");
  // Origin::parse's words, from the shared client.
  const refused = () =>
    app.texts().some((text) => text.startsWith("HTTP requires a local address"));
  await app.waitUntil(refused);
  expect(app.storage()).toEqual({});
});

const A = "http://127.0.0.1:9";
const B = "http://127.0.0.1:7";

/** Storage with `origins` saved, the first in use, each with its key. */
function saved(...origins: string[]): Record<string, string> {
  const storage: Record<string, string> = {
    servers: JSON.stringify(origins),
    "server-origin": origins[0],
  };
  for (const origin of origins) storage[`owner-key:${origin}`] = KEY;
  return storage;
}

test("a saved server opens at launch and its live connection starts", async () => {
  const app = await open("./App.tsx", { storage: saved(A) });
  await app.waitFor(`text:Server ${A}`);
  expect(app.texts()).toContain("Bots 0");
  // Nothing listens on port 9: the connection the server started fails.
  await app.waitFor("text:Live offline");
});

test("disconnecting opens the next saved server, then the connect form", async () => {
  const app = await open("./App.tsx", { storage: saved(A, B) });
  await app.waitFor(`text:Server ${A}`);
  await app.press("Disconnect");
  await app.waitFor(`text:Server ${B}`);
  expect(app.storage()[`owner-key:${A}`]).toBeUndefined();
  expect(JSON.parse(app.storage().servers)).toEqual([B]);
  await app.press("Disconnect");
  await app.waitFor("text:Connect");
  expect(app.storage()[`owner-key:${B}`]).toBeUndefined();
});

test("switching servers starts the new server's live connection", async () => {
  const app = await open("./App.tsx", { storage: saved(A, B) });
  await app.waitFor("text:Live offline");
  await app.press("Switch");
  await app.waitFor(`text:Server ${B}`);
  expect(app.storage()["server-origin"]).toBe(B);
  // The old server's connection ended, and the new one's fails on its own.
  await app.waitFor("text:Live offline");
});

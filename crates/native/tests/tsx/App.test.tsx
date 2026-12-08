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

test("a saved server opens at launch and its live connection starts", async () => {
  const origin = "http://127.0.0.1:9";
  const app = await open("./App.tsx", {
    storage: {
      servers: JSON.stringify([origin]),
      "server-origin": origin,
      [`owner-key:${origin}`]: KEY,
    },
  });
  await app.waitFor(`text:Server ${origin}`);
  expect(app.texts()).toContain("Bots 0");
  // Nothing listens on port 9, so the live connection retries.
  await app.waitFor("text:Live offline");
});

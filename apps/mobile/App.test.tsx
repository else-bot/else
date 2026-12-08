// The TSX app, headless: the connect form, and a saved server's bot list.
import { expect, open, test } from "nsh/test";

const KEY = "a".repeat(43);

test("with no server saved, the connect form shows", async () => {
  const app = await open("./App.tsx", { platform: "ios" });
  await app.waitFor("text:Connect to Your Server");
  expect(app.enabled("Connect")).toBe(false);
});

// Nothing listens on port 9: the server is saved but unreachable.
const ORIGIN = "http://127.0.0.1:9";
const saved = {
  servers: JSON.stringify([ORIGIN]),
  "server-origin": ORIGIN,
  [`owner-key:${ORIGIN}`]: KEY,
};

test("a saved server opens its bot list, which says it is reconnecting", async () => {
  const app = await open("./App.tsx", { storage: saved, platform: "ios" });
  await app.waitFor("text:Loading bots…");
  await app.waitUntil(() => app.texts().some((text) => text.startsWith("Reconnecting…")));
});

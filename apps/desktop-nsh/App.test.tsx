// The desktop app, headless. Each test points `Session.desktopProfile` at a
// profile path of its own that does not exist, so no test reads or writes a
// real profile. (The test VM cannot read or write files, so the registry's
// round trip with the GPUI desktop's file and its refusals are
// else-native's Rust tests.)
import { expect, open, test } from "nsh/test";

const KEY = "a".repeat(43);

/** A profile path nothing has written. */
function profile() {
  return `/tmp/else-desktop-test-${crypto.randomUUID()}/desktop.json`;
}

function start(path: string) {
  return open("./App.tsx", {
    platform: "macos",
    width: 1100,
    height: 720,
    modules: { "else-native": { "Session.desktopProfile": path } },
  });
}

test("with no server saved, the connect form shows and needs both fields", async () => {
  const app = await start(profile());
  await app.waitFor("text:Connect to Your Server");
  expect(app.enabled("Connect")).toBe(false);
  await app.type("Server address", "127.0.0.1:7878");
  expect(app.enabled("Connect")).toBe(false);
  await app.type("Owner key", KEY);
  expect(app.enabled("Connect")).toBe(true);
});

test("the connect form refuses plain http to a public host and stays on the form", async () => {
  const app = await start(profile());
  await app.type("Server address", "http://192.168.1.4:7878");
  await app.type("Owner key", KEY);
  await app.press("Connect");
  await app.waitUntil(() => app.texts().some((text) => text.startsWith("HTTP requires a local address")));
  expect(app.shows("text:Connect to Your Server")).toBe(true);
});

test("a server that does not answer is refused and stays on the form", async () => {
  const app = await start(profile());
  // Nothing listens on port 9.
  await app.type("Server address", "http://127.0.0.1:9");
  await app.type("Owner key", KEY);
  await app.press("Connect");
  await app.waitUntil(() => app.texts().some((text) => text.startsWith("Cannot reach http://127.0.0.1:9")));
  expect(app.shows("text:Connect to Your Server")).toBe(true);
});

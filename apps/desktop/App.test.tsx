// The desktop app, headless. Each test points `Session.desktopProfile` at a
// profile path of its own that does not exist, so no test reads or writes a
// real profile, and stands in for what the launch found on the machine
// (`else-native-desktop`'s `Local`, `WindowFrame`), so no test sees or
// starts a real installation or reads the window's saved frame. (The test
// VM cannot read or write files, so the registry's round trip with the GPUI
// desktop's file and its refusals are else-native's Rust tests; finding,
// trusting and starting an installation, the local attempt's phases and
// the window frame are else-native-desktop's, against temporary
// directories.)
import { expect, open, test } from "nsh/test";

const KEY = "a".repeat(43);

/** A profile path nothing has written. */
function profile() {
  return `/tmp/else-desktop-test-${crypto.randomUUID()}/desktop.json`;
}

const NOT_INSTALLED = {
  here: "this Mac",
  local: null,
  missing: {
    title: "No local server found",
    text: "else.bot's server is not installed on this Mac. Connect to a server elsewhere.",
  },
  seedAddress: null,
  seedKey: null,
  ownsSaved: false,
  profile: null,
};

const INSTALLED = {
  ...NOT_INSTALLED,
  local: { address: "127.0.0.1:7878", managed: true },
  missing: null,
};

function start(path: string, local: object = NOT_INSTALLED, extra: Record<string, unknown> = {}) {
  return open("./App.tsx", {
    platform: "macos",
    width: 1100,
    height: 720,
    modules: {
      "else-native": { "Session.desktopProfile": path },
      "else-native-desktop": {
        "Local.discover": local,
        // The card's live state is an accessor, which a stand-in cannot
        // give: the card shows a key not found.
        "Local.card": () => {
          throw new Error("no machine in tests");
        },
        "Local.start": () => null,
        "Local.abandon": () => undefined,
        // The window frame file is the machine's too.
        "WindowFrame.restore": null,
        "WindowFrame.remember": () => undefined,
        ...extra,
      },
    },
  });
}

async function remoteForm(path = profile()) {
  const app = await start(path);
  await app.waitFor("text:Start on this Mac");
  expect(app.shows("text:No local server found")).toBe(true);
  await app.press("Connect to a remote server");
  await app.waitFor("text:Connect to a remote server");
  return app;
}

test("with no server here, the welcome says so and the remote form needs both fields", async () => {
  const app = await remoteForm();
  expect(app.enabled("Connect to server")).toBe(false);
  await app.type("Server address", "127.0.0.1:7878");
  expect(app.enabled("Connect to server")).toBe(false);
  await app.type("Owner key", KEY);
  expect(app.enabled("Connect to server")).toBe(true);
  await app.press("Back to local setup");
  await app.waitFor("text:Start on this Mac");
});

test("the owner key stays hidden until its eye shows it, and hides again", async () => {
  const app = await remoteForm();
  await app.type("Owner key", KEY);
  await app.press("Show owner key");
  await app.waitFor("Hide owner key");
  expect(app.value("Owner key")).toBe(KEY);
  await app.press("Hide owner key");
  await app.waitFor("Show owner key");
  expect(app.enabled("Connect to server")).toBe(false);
});

test("the remote form refuses plain http to a public host and stays on the form", async () => {
  const app = await remoteForm();
  await app.type("Server address", "http://192.168.1.4:7878");
  await app.type("Owner key", KEY);
  await app.press("Connect to server");
  await app.waitUntil(() => app.texts().some((text) => text.startsWith("HTTP requires a local address")));
  expect(app.shows("text:Connect to a remote server")).toBe(true);
});

test("a server that does not answer is refused and stays on the form", async () => {
  const app = await remoteForm();
  // Nothing listens on port 9.
  await app.type("Server address", "http://127.0.0.1:9");
  await app.type("Owner key", KEY);
  await app.press("Connect to server");
  await app.waitUntil(() => app.texts().some((text) => text.startsWith("Cannot reach http://127.0.0.1:9")));
  expect(app.shows("text:Connect to a remote server")).toBe(true);
});

test("an installed server shows its card and starts only on request", async () => {
  let starts = 0;
  const app = await start(profile(), INSTALLED, {
    "Local.start": () => {
      starts += 1;
      return null;
    },
  });
  await app.waitFor("text:Local server");
  expect(app.shows("text:127.0.0.1:7878")).toBe(true);
  expect(app.shows("text:Local setup is incomplete")).toBe(true);
  expect(app.shows("text:● Setup needed")).toBe(true);
  expect(starts).toBe(0);
  await app.press("Try local again");
  await app.waitUntil(() => starts === 1);
  await app.press("Edit configuration");
  await app.waitFor("text:Connect to a remote server");
});

test("the saved installed server starts again at launch", async () => {
  let starts = 0;
  const app = await start(profile(), { ...INSTALLED, ownsSaved: true }, {
    "Local.start": () => {
      starts += 1;
      return null;
    },
  });
  await app.waitFor("text:Local server");
  await app.waitUntil(() => starts === 1);
});

test("a launcher that names a remote server opens the remote form filled in", async () => {
  const app = await start(profile(), {
    ...NOT_INSTALLED,
    missing: { title: "No local server configured", text: "This session names no server on this machine. Connect to a server." },
    seedAddress: "https://else.example.com",
    seedKey: KEY,
  });
  await app.waitFor("text:Connect to a remote server");
  expect(app.enabled("Connect to server")).toBe(true);
});

test("on macOS closing the window hides the app and reopening shows it", async () => {
  const app = await start(profile());
  await app.waitFor("text:Start on this Mac");
  await app.window("main").pressClose();
  expect(app.window("main").state()?.visible).toBe(false);
  expect(app.windowIds()).toEqual(["main"]);
  expect(app.quit()).toBe(false);
  await app.reopen();
  expect(app.window("main").state()?.visible).toBe(true);
});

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


// The pages that create and organize bots, opened on their own
// (`Pages.tsx`), since the runner cannot press header buttons or menus.
const page = (route: object) => ({ storage: { ...saved, route: JSON.stringify(route) }, platform: "ios" as const });

test("New Bot starts empty, at the server's default model when it cannot list them", async () => {
  const app = await open("./Pages.tsx", page({ name: "new-bot" }));
  await app.waitFor("text:The server's default");
  expect(app.shows("text:Starts at the server's default provider and model. Change it later from the bot's chat.")).toBe(true);
  expect(app.value("Name")).toBe("");
  // Twelve shapes and twelve colors, one of each picked.
  expect(app.count("Star")).toBe(1);
  expect(app.count("Blue")).toBe(1);
});

test("closing New Bot with a name typed asks before discarding it", async () => {
  const app = await open("./Pages.tsx", page({ name: "new-bot" }));
  await app.waitFor("text:The server's default");
  await app.type("Name", "Ada");
  await app.back();
  await app.waitUntil(() => app.dialogs().some((d) => d.buttons.includes("Discard Changes")));
  const asked = app.dialogs().find((d) => d.sheet)!;
  expect(asked.buttons).toEqual(["Keep Editing", "Discard Changes"]);
});

test("Categories lists none yet and offers New Category, which opens its editor", async () => {
  const app = await open("./Pages.tsx", page({ name: "categories" }));
  await app.waitFor("text:Categories group your bots here and on the desktop. Move a bot into one from its details.");
  await app.press("New Category");
  await app.waitFor("Name");
  expect(app.shows("Move Up")).toBe(false);
  expect(app.shows("Delete Category")).toBe(false);
});

test("a bot in no category shows Unassigned picked", async () => {
  const app = await open("./Pages.tsx", page({ name: "category-picker", bot: "00000000-0000-4000-8000-000000000001" }));
  await app.waitFor("text:Unassigned");
  expect(app.shows("Selected")).toBe(true);
  expect(app.shows("New Category")).toBe(true);
});

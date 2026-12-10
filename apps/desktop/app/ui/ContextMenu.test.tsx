// Context menus: drawn in the window on Linux, the platform's elsewhere.
import { expect, open, test } from "nsh/test";

const linux = () => open("./MenuFixture.tsx", { platform: "linux", width: 640, height: 480 });

test("on Linux a secondary click draws the menu in the window and a press chooses", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  expect(app.menu()).toBeNull();
  await app.waitFor("label:Rename");
  await app.press("label:Rename");
  await app.waitFor("text:closed 1");
  // The choice ran before the menu's promise resolved.
  expect(app.shows("text:events selected,closed")).toBe(true);
  expect(app.shows("label:Rename")).toBe(false);
});

test("a disabled item takes no press and leaves the menu open", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  await app.waitFor("label:Locked");
  expect(app.enabled("label:Locked")).toBe(false);
  expect(app.shows("text:chosen none")).toBe(true);
  expect(app.shows("label:Rename")).toBe(true);
});

test("hovering a submenu's row opens it, and its item is chosen", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  await app.hover("label:Move to");
  await app.waitFor("label:Work");
  await app.press("label:Home");
  await app.waitFor("text:chosen home");
  expect(app.shows("label:Work")).toBe(false);
});

test("the keyboard moves through the menu, into a submenu and chooses", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  await app.waitFor("label:Rename");
  // Rename, Muted, then Move to: Locked is disabled and skipped.
  await app.keyboard.press("down");
  await app.keyboard.press("down");
  await app.keyboard.press("down");
  await app.keyboard.press("right");
  await app.waitFor("label:Work");
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  await app.waitFor("text:chosen home");
});

test("Up with no row active starts at the last row", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  await app.waitFor("label:Rename");
  await app.keyboard.press("up");
  await app.keyboard.press("right");
  await app.waitFor("label:Work");
});

test("a menu a focused button opened takes Return, not the button", async () => {
  const app = await linux();
  await app.keyboard.press("tab");
  await app.keyboard.press("space");
  await app.waitFor("label:Rename");
  // Below the button that opened it.
  await app.waitUntil(() => (app.viewStyle("id:context-menu-0")?.effectiveOpacity ?? 0) === 1);
  const opener = app.layout("label:Open")!;
  const menu = app.layout("id:context-menu-0")!;
  expect(menu.y).toBe(opener.y + opener.height);
  await app.keyboard.press("down");
  await app.keyboard.press("enter");
  await app.waitFor("text:chosen rename");
  await app.waitFor("text:closed 1");
});

test("Escape closes a submenu, then the menu, without choosing", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  await app.hover("label:Move to");
  await app.waitFor("label:Work");
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("label:Work"));
  expect(app.shows("label:Rename")).toBe(true);
  await app.keyboard.press("escape");
  await app.waitFor("text:closed 1");
  expect(app.shows("label:Rename")).toBe(false);
  expect(app.shows("text:chosen none")).toBe(true);
});

test("a press outside the menu closes it without choosing", async () => {
  const app = await linux();
  await app.rightClick("label:Target");
  await app.waitFor("label:Rename");
  await app.press("id:context-menu-backdrop", { position: { x: 600, y: 440 } });
  await app.waitFor("text:closed 1");
  expect(app.shows("label:Rename")).toBe(false);
  expect(app.shows("text:chosen none")).toBe(true);
});

test("a menu opened at the window's corner stays inside the window", async () => {
  const app = await linux();
  await app.rightClick("label:Corner");
  await app.waitFor("label:Rename");
  await app.waitUntil(() => (app.viewStyle("id:context-menu-0")?.effectiveOpacity ?? 0) === 1);
  const menu = app.layout("id:context-menu-0");
  expect(menu).not.toBeNull();
  expect(menu!.x + menu!.width).toBeLessThanOrEqual(640);
  expect(menu!.y + menu!.height).toBeLessThanOrEqual(480);
  expect(menu!.x).toBeGreaterThanOrEqual(0);
  expect(menu!.y).toBeGreaterThanOrEqual(0);
});

test("on macOS the menu is the platform's", async () => {
  const app = await open("./MenuFixture.tsx", { platform: "macos" });
  await app.rightClick("label:Target");
  expect(app.menu()?.map((entry) => entry.label)).toContain("Rename");
  await app.chooseMenuItem("Rename");
  await app.waitFor("text:chosen rename");
});

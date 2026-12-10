// Swipe actions and swipe to reply, on a fixture, and where a swiped row
// rests.
import { expect, open, test } from "nsh/test";
import { rest } from "./Swipe";

const fixture = () => open("./SwipeFixture.tsx", { platform: "ios" });
const done = (app: Awaited<ReturnType<typeof fixture>>) => app.texts().at(-1) ?? "";

test("a tap on a closed row opens it", async () => {
  const app = await fixture();
  await app.press("label:Row");
  expect(done(app)).toBe("opened");
});

// The headless engine places views at their layout boxes, transforms aside,
// so an open row still covers its actions there and a press on one fails as
// covered. Screen readers reach a side's actions only while it is open, so
// that is what the test reads.
test("a swipe past half leaves the actions open and a tap on the row closes them", async () => {
  const app = await fixture();
  const actionsShown = () => app.accessibility("label:Mute") !== null;
  expect(actionsShown()).toBe(false);
  await app.drag("label:Row", { x: -100 });
  expect(actionsShown()).toBe(true);
  // A tap on the open row closes it rather than opening it.
  await app.press("label:Row");
  expect(actionsShown()).toBe(false);
  expect(done(app)).toBe("");
});

test("a short swipe springs back and runs nothing", async () => {
  const app = await fixture();
  await app.drag("label:Row", { x: 20 });
  await app.press("label:Row");
  expect(done(app)).toBe("opened");
});

test("a long swipe runs that side's first action", async () => {
  const app = await fixture();
  await app.drag("label:Row", { x: -380 });
  await app.waitUntil(() => done(app) === "ran delete");
  await app.drag("label:Row", { x: 200 });
  await app.waitUntil(() => done(app) === "ran delete, ran read");
});

test("a drag right past the mark replies to a message; a shorter one does not", async () => {
  const app = await fixture();
  await app.drag("label:Message", { x: 40 });
  await app.wait(300);
  expect(done(app)).not.toContain("replied");
  await app.drag("label:Message", { x: 80 });
  await app.waitUntil(() => done(app) === "replied");
});

test("a drag rests open past half and runs the first action when long", () => {
  expect(rest(10, 1, 2)).toBe("closed");
  expect(rest(-80, 1, 2)).toBe("trailing");
  expect(rest(-400, 1, 2)).toBe("run-trailing");
  expect(rest(50, 1, 2)).toBe("leading");
  expect(rest(200, 1, 2)).toBe("run-leading");
  // No leading actions.
  expect(rest(200, 0, 2)).toBe("closed");
});

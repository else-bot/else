// Swipe actions and swipe to reply, on a fixture: where a row rests is
// Rust's (`Swipe.rest`).
import { expect, open, test } from "nsh/test";

const fixture = () => open("./SwipeFixture.tsx", { platform: "ios" });
const done = (app: Awaited<ReturnType<typeof fixture>>) => app.texts().at(-1) ?? "";

test("a tap on a closed row opens it", async () => {
  const app = await fixture();
  await app.press("label:Row");
  expect(done(app)).toBe("opened");
});

test("a swipe past half leaves the actions open; a tap runs one and a tap on the row closes them", async () => {
  const app = await fixture();
  await app.drag("label:Row", { x: -100 });
  await app.press("label:Mute");
  await app.waitUntil(() => done(app) === "ran mute");
  // Open again, a tap on the row closes it rather than opening it.
  await app.drag("label:Row", { x: 60 });
  await app.press("label:Row");
  expect(done(app)).toBe("ran mute");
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

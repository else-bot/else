// The shell's panes in a narrow window, as GPUI fitted them.
import { expect, test } from "nsh/test";
import { fitPanes } from "./panes";

test("a wide window shows the sidebar and the saved details width", () => {
  expect(fitPanes(1024, 240, 336, true)).toEqual({ sidebarShown: true, sidebar: 240, details: 336 });
});

test("a half-screen window hides the sidebar while details show", () => {
  // A 941-point window less the 76-point server rail.
  expect(fitPanes(865, 240, 336, true)).toEqual({ sidebarShown: false, sidebar: 240, details: 336 });
});

test("without details the sidebar stays however narrow the window", () => {
  expect(fitPanes(600, 240, 336, false).sidebarShown).toBe(true);
});

test("the smallest window narrows the sidebar so the conversation keeps 360", () => {
  // The 640-point minimum window less the 76-point server rail.
  expect(fitPanes(564, 240, 336, false)).toEqual({ sidebarShown: true, sidebar: 204, details: 280 });
  expect(fitPanes(500, 240, 336, false).sidebar).toBe(180);
});

test("the details panel leaves the conversation its room, down to its minimum", () => {
  expect(fitPanes(700, 240, 500, true)).toEqual({ sidebarShown: false, sidebar: 240, details: 340 });
  expect(fitPanes(564, 240, 336, true)).toEqual({ sidebarShown: false, sidebar: 204, details: 280 });
});

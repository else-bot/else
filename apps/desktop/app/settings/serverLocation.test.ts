// Where the server editor starts, as GPUI's editor did.
import { expect, test } from "nsh/test";
import { initialLocation } from "./serverLocation";

test("editing this machine's saved server starts on This machine", () => {
  expect(initialLocation("127.0.0.1:7878", "127.0.0.1:7878")).toBe("local");
});

test("editing another server starts on Remote server", () => {
  expect(initialLocation("127.0.0.1:7878", "else.example.com")).toBe("remote");
});

test("adding starts on this machine's server only when there is one", () => {
  expect(initialLocation("127.0.0.1:7878", null)).toBe("local");
  expect(initialLocation(null, null)).toBe("remote");
  expect(initialLocation(null, "127.0.0.1:7878")).toBe("remote");
});

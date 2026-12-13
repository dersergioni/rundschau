import { expect, test } from "@playwright/test";
import { parse, searchAt, timelineAt } from "../../src/router.js";
import { when } from "../../src/time.js";

test("each view has an address", () => {
  expect(parse("/")).toEqual({ view: "timeline", folder: null, tag: null });
  expect(parse("/folder/12")).toEqual({ view: "timeline", folder: 12, tag: null });
  expect(parse("/folder/12", "?tag=Fish%20%26%20Chips")).toEqual({ view: "timeline", folder: 12, tag: "Fish & Chips" });
  expect(parse("/", "?tag=")).toEqual({ view: "timeline", folder: null, tag: null });
  expect(timelineAt(12, "Fish & Chips")).toBe("/folder/12?tag=Fish%20%26%20Chips");
  expect(timelineAt(null, null)).toBe("/");
  expect(parse("/search")).toEqual({ view: "search", sought: "" });
  expect(parse("/search", "?q=Fish%20%26%20Chips")).toEqual({ view: "search", sought: "Fish & Chips" });
  expect(searchAt("Fish & Chips")).toBe("/search?q=Fish%20%26%20Chips");
  expect(searchAt("")).toBe("/search");
  expect(parse("/bookmarks")).toEqual({ view: "bookmarks" });
  expect(parse("/sources")).toEqual({ view: "sources" });
  for (const path of ["/folder/", "/folder/x", "/folder/1/2", "/sources/", "/other"]) {
    expect(parse(path), path).toBeNull();
  }
});

test("a time is a clock today, a day this year and a date before", () => {
  const now = new Date(2026, 11, 9, 18, 40);
  const at = (...date: [number, number, number, number, number]) => new Date(...date).getTime() / 1000;
  expect(when(at(2026, 11, 9, 7, 5), now)).toBe("07:05");
  expect(when(at(2026, 11, 8, 23, 59), now)).toBe("8 Dec, 23:59");
  expect(when(at(2025, 11, 31, 12, 0), now)).toBe("31 Dec 2025");
});

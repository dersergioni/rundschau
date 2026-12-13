import { expect, test } from "@playwright/test";
import { follow, parse, timelineAt } from "../../src/router.js";
import { when } from "../../src/time.js";

test("each view has an address", () => {
  const timeline = (folder: number | null, tag: string | null, sought = "") => ({
    view: "timeline",
    folder,
    tag,
    sought,
  });
  expect(parse("/")).toEqual(timeline(null, null));
  expect(parse("/folder/12")).toEqual(timeline(12, null));
  expect(parse("/folder/12", "?tag=Fish%20%26%20Chips")).toEqual(timeline(12, "Fish & Chips"));
  expect(parse("/", "?tag=&q=")).toEqual(timeline(null, null));
  expect(parse("/", "?tag=News&q=C%2B%2B%20")).toEqual(timeline(null, "News", "C++ "));
  expect(timelineAt(12, "Fish & Chips")).toBe("/folder/12?tag=Fish%20%26%20Chips");
  expect(timelineAt(12, "News", "C++ ")).toBe("/folder/12?tag=News&q=C%2B%2B%20");
  expect(timelineAt(null, null, "a")).toBe("/?q=a");
  expect(timelineAt(null, null)).toBe("/");
  expect(parse("/bookmarks")).toEqual({ view: "bookmarks" });
  expect(parse("/sources")).toEqual({ view: "sources" });
  for (const path of ["/search", "/folder/", "/folder/x", "/folder/1/2", "/sources/", "/other"]) {
    expect(parse(path), path).toBeNull();
  }
});

test("a search goes along from one timeline to another, and to no other view", () => {
  const [all, photo, sources] = [parse("/", "?q=sun")!, parse("/folder/2")!, parse("/sources")!];
  expect(follow("/folder/2", all, photo)).toBe("/folder/2?q=sun");
  expect(follow("/sources", all, sources)).toBe("/sources");
  expect(follow("/folder/2", sources, photo)).toBe("/folder/2");
  expect(follow("/folder/2", photo, photo)).toBe("/folder/2");
});

test("a time is a clock today, a day this year and a date before", () => {
  const now = new Date(2026, 11, 9, 18, 40);
  const at = (...date: [number, number, number, number, number]) => new Date(...date).getTime() / 1000;
  expect(when(at(2026, 11, 9, 7, 5), now)).toBe("07:05");
  expect(when(at(2026, 11, 8, 23, 59), now)).toBe("8 Dec, 23:59");
  expect(when(at(2025, 11, 31, 12, 0), now)).toBe("31 Dec 2025");
});

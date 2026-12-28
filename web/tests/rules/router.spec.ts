import { expect, test } from "@playwright/test";
import { ALL, follow, parse, queryOf, timelineAt, withTag } from "../../src/router.js";
import { when } from "../../src/time.js";

test("each view has an address", () => {
  const timeline = (folder: number | null, tag: string | null, sought = "") => ({
    view: "timeline",
    ...ALL,
    folder,
    tag,
    sought,
  });
  expect(parse("/")).toEqual(timeline(null, null));
  expect(parse("/folder/12")).toEqual(timeline(12, null));
  expect(parse("/folder/12", "?tag=Fish%20%26%20Chips")).toEqual(timeline(12, "Fish & Chips"));
  expect(parse("/", "?tag=&q=")).toEqual(timeline(null, null));
  expect(parse("/", "?tag=News&q=C%2B%2B%20")).toEqual(timeline(null, "News", "C++ "));
  expect(timelineAt({ ...ALL, folder: 12, tag: "Fish & Chips" })).toBe("/folder/12?tag=Fish%20%26%20Chips");
  expect(timelineAt({ ...ALL, folder: 12, tag: "News" }, "C++ ")).toBe("/folder/12?tag=News&q=C%2B%2B%20");
  expect(timelineAt(ALL, "a")).toBe("/?q=a");
  expect(timelineAt(ALL)).toBe("/");
  const bbc = { ...ALL, source: 7 };
  expect(parse("/source/7", "?q=sun")).toEqual({ view: "timeline", ...bbc, sought: "sun" });
  expect(parse("/source/7", "?tag=News")).toEqual({ view: "timeline", ...bbc, tag: "News", sought: "" });
  expect(timelineAt({ ...bbc, tag: "News" })).toBe("/source/7?tag=News");
  expect(timelineAt(bbc, "sun")).toBe("/source/7?q=sun");
  expect(queryOf(bbc)).toBe("source=7");
  expect(parse("/bookmarks")).toEqual({ view: "bookmarks", tag: null });
  expect(parse("/bookmarks", "?tag=Fish%20%26%20Chips")).toEqual({ view: "bookmarks", tag: "Fish & Chips" });
  expect(withTag("/bookmarks", "Fish & Chips")).toBe("/bookmarks?tag=Fish%20%26%20Chips");
  expect(withTag("/bookmarks", null)).toBe("/bookmarks");
  expect(parse("/sources")).toEqual({ view: "sources" });
  for (const path of ["/search", "/folder/", "/folder/x", "/folder/1/2", "/source/", "/sources/", "/other"]) {
    expect(parse(path), path).toBeNull();
  }
});

test("a search goes along from one timeline to another, and to no other view", () => {
  const [all, photo, sources] = [parse("/", "?q=sun")!, parse("/folder/2")!, parse("/sources")!];
  expect(follow("/folder/2", all, photo)).toBe("/folder/2?q=sun");
  expect(follow("/sources", all, sources)).toBe("/sources");
  expect(follow("/folder/2", sources, photo)).toBe("/folder/2");
  expect(follow("/folder/2", photo, photo)).toBe("/folder/2");
  // The name of a source opens all that it has.
  expect(follow("/source/7", all, parse("/source/7")!)).toBe("/source/7");
  expect(follow("/", parse("/source/7", "?q=sun")!, parse("/")!)).toBe("/?q=sun");
});

test("a time is a clock today, a day this year and a date before", () => {
  const now = new Date(2026, 11, 9, 18, 40);
  const at = (...date: [number, number, number, number, number]) => new Date(...date).getTime() / 1000;
  expect(when(at(2026, 11, 9, 7, 5), now)).toBe("07:05");
  expect(when(at(2026, 11, 8, 23, 59), now)).toBe("8 Dec, 23:59");
  expect(when(at(2025, 11, 31, 12, 0), now)).toBe("31 Dec 2025");
});

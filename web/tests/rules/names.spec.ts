import { expect, test } from "@playwright/test";
import { named, sourcesIn } from "../../src/names.js";
import { ALL } from "../../src/router.js";

const source = (id: number, title: string, folder_id = 1, tags: string[] = []) => ({ id, title, folder_id, tags });
const ids = (sources: { id: number }[]) => sources.map((s) => s.id);

test("a source is found by the beginnings of the words of its name", () => {
  const sources = [
    source(1, "BBC News"),
    source(2, "Süddeutsche Zeitung"),
    source(3, "The Guardian"),
    source(4, "Чёрным по белому"),
  ];
  const found = (typed: string) => ids(named(typed, sources));
  expect(found("bbc")).toEqual([1]);
  expect(found("new bb")).toEqual([1]);
  expect(found("guard")).toEqual([3]);
  expect(found("sud")).toEqual([2]);
  expect(found("ЧЕРН")).toEqual([4]);
  expect(found("ews")).toEqual([]);
  expect(found("bbc guardian")).toEqual([]);
  expect(found("+ ")).toEqual([]);
});

test("a timeline has the sources of its folder that carry its tag, and that of one source has none", () => {
  const sources = [source(1, "Clip", 1, ["YouTube"]), source(2, "News"), source(3, "Talk", 2, ["YouTube"])];
  const within = (scope: object) => ids(sourcesIn({ ...ALL, ...scope }, sources));
  expect(within({})).toEqual([1, 2, 3]);
  expect(within({ folder: 1 })).toEqual([1, 2]);
  expect(within({ tag: "YouTube" })).toEqual([1, 3]);
  expect(within({ folder: 2, tag: "YouTube" })).toEqual([3]);
  expect(within({ source: 2 })).toEqual([]);
});

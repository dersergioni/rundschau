import type { Card } from "../../src/api.js";
import { expect, test } from "./reader.js";

/** An entry that the search finds, as the server gives it. */
const card = (n: number): Card => ({
  id: n,
  headline: `Found ${n}`,
  link: `https://example.org/${n}`,
  source: "News",
  time: 1_800_000_000 - n * 60,
  place: null,
  bookmarked: false,
  description: "",
  picture: false,
  discussion: null,
});

test("the reader searches the headlines, and what is found comes page by page", async ({ page, reader }) => {
  // The index of the search is made by the server from the feeds that it
  // fetches, and the server of the tests fetches none: its answers are given here.
  const asked: Record<string, string>[] = [];
  await page.route("**/api/search?*", (route) => {
    const sought = new URL(route.request().url()).searchParams;
    asked.push(Object.fromEntries(sought));
    if (sought.get("q") === "nothing") return route.fulfill({ json: { cards: [], more: false } });
    const first = !sought.has("id");
    return route.fulfill({ json: { cards: (first ? [1, 2] : [3]).map(card), more: first } });
  });
  await page.goto(reader.url);
  await page.getByRole("link", { name: "Search" }).click();
  await expect(page).toHaveTitle("Search - rundschau");
  const field = page.getByPlaceholder("Words of a headline");
  await expect(field).toBeFocused();

  await field.fill("выборы 2026");
  await page.keyboard.press("Enter");
  const found = page.locator(".card .headline");
  await expect(found).toHaveText(["Found 1", "Found 2"]);
  // "More" from the keyboard goes on from the first entry that it brings.
  await page.getByRole("button", { name: "More" }).focus();
  await page.keyboard.press("Enter");
  await expect(found).toHaveText(["Found 1", "Found 2", "Found 3"]);
  await expect(found.nth(2)).toBeFocused();
  await expect(page.getByRole("button", { name: "More" })).toHaveCount(0);
  expect(asked).toEqual([{ q: "выборы 2026" }, { q: "выборы 2026", time: String(card(2).time), id: "2" }]);

  await field.fill("nothing");
  await page.keyboard.press("Enter");
  await expect(page.locator(".end")).toHaveText("Nothing found");
  await expect(found).toHaveCount(0);
});

test("a search has an address, and the reader comes back to it", async ({ page, reader }) => {
  await page.route("**/api/search?*", (route) => route.fulfill({ json: { cards: [1, 2].map(card), more: false } }));
  await page.goto(`${reader.url}/search`);
  await page.getByPlaceholder("Words of a headline").fill("Fish & Chips");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/search\?q=Fish%20%26%20Chips$/);
  const found = page.locator(".card .headline");
  await expect(found).toHaveText(["Found 1", "Found 2"]);

  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(found).toHaveCount(0);
  await page.goBack();
  await expect(page.getByPlaceholder("Words of a headline")).toHaveValue("Fish & Chips");
  await expect(found).toHaveText(["Found 1", "Found 2"]);
});

test("a search that the server refuses says why", async ({ page, reader }) => {
  await page.goto(`${reader.url}/search`);
  await page.getByPlaceholder("Words of a headline").fill("a".repeat(201));
  await page.getByRole("button", { name: "Search" }).click();
  await expect(page.locator(".end")).toHaveText("Failed: the search is too long");
});

import type { Page } from "@playwright/test";
import { expect, giveLook, test } from "./reader.js";

const bookmark = (page: Page, headline: string) =>
  page.locator(".card").filter({ hasText: headline }).getByRole("button", { name: "Bookmark" });

test("a bookmarked entry stands in the list of bookmarks until its bookmark goes", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 5);
  await page.goto(reader.url);
  await bookmark(page, "News 2").click();
  await bookmark(page, "News 4").click();
  await expect(bookmark(page, "News 4")).toHaveAttribute("aria-pressed", "true");

  // The entry is marked as a whole, in the other looks as well.
  const marked = page.locator(".card.bookmarked .headline");
  await expect(marked).toHaveText(["News 2", "News 4"]);
  for (const [look, name] of [
    ["small", "list with pictures"],
    ["pictures", "tiles"],
  ] as const) {
    await giveLook(page, name);
    await expect(page.locator(`.card.${look}`)).toHaveCount(5);
    await expect(marked).toHaveText(["News 2", "News 4"]);
  }
  await giveLook(page, "list");

  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(page).toHaveTitle("Bookmarks - rundschau");
  await expect(page.locator(".card .headline")).toHaveText(["News 4", "News 2"]);

  await bookmark(page, "News 4").click();
  await expect(bookmark(page, "News 4")).toHaveAttribute("aria-pressed", "false");
  await page.reload();
  await expect(page.locator(".card .headline")).toHaveText(["News 2"]);

  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(bookmark(page, "News 2")).toHaveAttribute("aria-pressed", "true");
  await expect(bookmark(page, "News 4")).toHaveAttribute("aria-pressed", "false");
});

test("an entry that is discussed elsewhere has a link to the discussion", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 1);
  const lobsters = reader.source("Lobsters");
  reader.entries(lobsters, 2);
  reader.discussed(lobsters);
  await page.goto(reader.url);
  const card = (headline: string) => page.locator(".card").filter({ hasText: headline });
  await expect(card("News 1").locator(".meta")).toHaveText(/^News\s· [^·]+$/);
  await expect(card("News 1").locator(".discussion")).toHaveCount(0);

  const comments = card("Lobsters 2").getByRole("link", { name: "comments" });
  await expect(card("Lobsters 2").locator(".meta")).toHaveText(/^Lobsters\s· [^·]+\s· comments$/);
  await expect(comments).toHaveAttribute("href", "https://example.net/discussion/2");
  await expect(comments).toHaveAttribute("target", "_blank");
  await expect(card("Lobsters 2").locator(".headline")).toHaveAttribute("href", "https://example.org/2");

  // In the list of bookmarks as well.
  await card("Lobsters 2").getByRole("button", { name: "Bookmark" }).click();
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(card("Lobsters 2").getByRole("link", { name: "comments" })).toBeVisible();
});

test("a card names the tags of its source, and a short video says so", async ({ page, reader }) => {
  const clip = reader.source("Clip");
  reader.entries(clip, 1);
  reader.tag(clip, "YouTube");
  reader.tag(clip, "German");
  reader.shorts(clip);
  reader.entries(reader.source("News"), 1);
  await page.context().route("https://www.youtube.com/**", (route) => route.fulfill({ body: "" }));
  await page.goto(`${reader.url}/sources/hidden`);
  const shown = page.waitForResponse((r) => r.url().endsWith("/api/shorts") && r.ok());
  await page.getByRole("checkbox", { name: "Show YouTube Shorts in the timelines" }).check();
  await shown;
  await page.goto(reader.url);
  const card = (headline: string) => page.locator(".card").filter({ hasText: headline });
  for (const look of ["list", "list with pictures", "tiles"] as const) {
    await giveLook(page, look);
    await expect(card("Clip 1").locator(".meta")).toHaveText(/^Clip\s· [^·]+\s· #German #YouTube$/);
    await expect(card("Clip 1").locator(".labels")).toHaveText("short");
    await expect(card("News 1").locator(".meta")).toHaveText(/^News\s· [^·]+$/);
    await expect(card("News 1").locator(".labels")).toBeHidden();
  }

  // Once it is watched it says both, in the bookmarks as well.
  await card("Clip 1").getByRole("button", { name: "Bookmark" }).click();
  const opened = page.waitForResponse((r) => r.url().endsWith("/opened") && r.ok());
  const popup = page.waitForEvent("popup");
  await card("Clip 1").locator(".headline").click();
  await (await popup).close();
  await opened;
  await expect(card("Clip 1").locator(".labels span")).toHaveText(["watched", "short"]);
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(card("Clip 1").locator(".labels span")).toHaveText(["watched", "short"]);
  await expect(card("Clip 1").locator(".meta")).toHaveText(/#German #YouTube$/);
});

test("an entry whose article the reader has opened is fainter on its cards", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 3);
  await page.context().route("https://example.org/**", (route) => route.fulfill({ body: "" }));
  await page.goto(reader.url);
  const card = (headline: string) => page.locator(".card").filter({ hasText: headline });
  const taken = (path: string) =>
    page.waitForResponse((r) => r.request().method() === "PUT" && r.url().endsWith(path) && r.ok());
  const opened = taken("/opened");
  const popup = page.waitForEvent("popup");
  await card("News 2").locator(".headline").click();
  await (await popup).close();
  await expect(page.locator(".card.opened .headline")).toHaveText(["News 2"]);

  // The server keeps the mark, for the other views and devices.
  const bookmarked = taken("/bookmark");
  await bookmark(page, "News 2").click();
  await Promise.all([opened, bookmarked]);
  await page.reload();
  await expect(card("News 2")).toHaveClass(/\bopened\b/);
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(card("News 2")).toHaveClass(/\bopened\b/);
});

test("the bookmarks of the watched entries go with one press and come back on Undo", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 4);
  await page.context().route("https://example.org/**", (route) => route.fulfill({ body: "" }));
  await page.goto(reader.url);
  for (const headline of ["News 1", "News 2", "News 3"]) await bookmark(page, headline).click();
  await page.getByRole("link", { name: "Bookmarks" }).click();
  const headlines = page.locator(".card .headline");
  await expect(headlines).toHaveText(["News 3", "News 2", "News 1"]);
  const clear = page.getByRole("button", { name: "Remove watched" });
  const undo = page.getByRole("button", { name: "Undo" });
  await expect(clear).toBeHidden();

  for (const headline of ["News 3", "News 1"]) {
    const opened = page.waitForResponse((r) => r.url().endsWith("/opened") && r.ok());
    const popup = page.waitForEvent("popup");
    await page.locator(".card").filter({ hasText: headline }).locator(".headline").click();
    await (await popup).close();
    await opened;
  }
  await clear.press("Enter");
  await expect(headlines).toHaveText(["News 2"]);
  await expect(undo).toBeFocused();
  await undo.press("Enter");
  await expect(headlines).toHaveText(["News 3", "News 2", "News 1"]);
  await expect(clear).toBeFocused();
  await expect(undo).toBeHidden();

  // The server has them back in their places, and takes them away again.
  await page.reload();
  await expect(headlines).toHaveText(["News 3", "News 2", "News 1"]);
  await clear.click();
  await expect(headlines).toHaveText(["News 2"]);
  await page.reload();
  await expect(headlines).toHaveText(["News 2"]);
  await expect(clear).toBeHidden();
  await expect(undo).toBeHidden();
});

test("the bookmarks have a look of their own", async ({ page, reader }) => {
  const news = reader.source("News");
  reader.entries(news, 3);
  reader.pictures(news);
  await page.goto(reader.url);
  for (const headline of ["News 1", "News 2"]) await bookmark(page, headline).click();
  await page.getByRole("link", { name: "Bookmarks" }).click();
  const headlines = page.locator(".card .headline");
  await expect(headlines).toHaveText(["News 2", "News 1"]);
  await giveLook(page, "list with pictures");
  await expect(page.locator(".card.small .picture")).toHaveCount(2);
  await expect(headlines).toHaveText(["News 2", "News 1"]);

  // It is kept, and the timeline has the look that it had.
  await page.reload();
  await expect(page.locator(".card.small")).toHaveCount(2);
  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(page.locator(".card")).toHaveCount(3);
  await expect(page.locator(".picture")).toHaveCount(0);

  // "For all" of a timeline reaches the bookmarks, and theirs the timelines.
  await giveLook(page, "tiles");
  const forAll = page.getByRole("button", { name: "For all" });
  await forAll.click();
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(page.locator(".tiles .card.pictures")).toHaveCount(2);
  await giveLook(page, "list with pictures");
  await forAll.click();
  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(page.locator(".card.small")).toHaveCount(3);
});

test("an entry whose bookmark is on its way stands in the list already", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 2);
  await page.goto(reader.url);
  await page.route("**/bookmark", async (route) => {
    await new Promise((done) => setTimeout(done, 400));
    await route.continue();
  });
  await page.getByRole("button", { name: "Bookmark" }).first().click();
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(page.locator(".card")).toHaveCount(1);
});

test("a reader without bookmarks is told so", async ({ page, reader }) => {
  await page.goto(`${reader.url}/bookmarks`);
  await expect(page.locator(".end")).toHaveText("No bookmarks");
});

test("a list that the server did not give comes when the server answers again", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 5);
  await page.goto(reader.url);
  await bookmark(page, "News 2").click();
  await expect(bookmark(page, "News 2")).toHaveAttribute("aria-pressed", "true");

  // The server fails, which is no answer either.
  await page.route("**/api/bookmarks", (route) => route.fulfill({ status: 503 }));
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(page.getByRole("status")).toBeVisible();
  await expect(page.locator(".card")).toHaveCount(0);
  await expect(page.locator(".end")).toHaveText("Waiting for the server");

  await page.unroute("**/api/bookmarks");
  await expect(page.locator(".card .headline")).toHaveText(["News 2"], { timeout: 15_000 });
  await expect(page.getByRole("status")).toBeHidden();
});

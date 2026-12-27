import type { Page } from "@playwright/test";
import { expect, giveLook, test } from "./reader.js";

const headlines = (page: Page) => page.locator(".card .headline");
const title = (page: Page) => page.locator("#title");
const sourceOf = (page: Page, headline: string) =>
  page.locator(".card", { has: page.getByText(headline, { exact: true }) }).locator(".source");

test("the name of a source on a card leads to the timeline of that source", async ({ page, reader }) => {
  const [news, photo] = [reader.source("News"), reader.source("Photo story", reader.folder("Photo"))];
  reader.entries(news, 30, 2);
  reader.entries(photo, 30);
  await page.goto(reader.url);
  await sourceOf(page, "Photo story 1").click();
  await expect(page).toHaveURL(`${reader.url}/source/${photo}`);
  await expect(title(page)).toHaveText("Photo story");
  await expect(page).toHaveTitle("Photo story");
  await expect(headlines(page)).toHaveText(Array.from({ length: 30 }, (_, n) => `Photo story ${n + 1}`));
  // No folder and no tag in the side panel is the one on the screen.
  await expect(page.locator("#side a[aria-current]")).toHaveCount(0);

  // The backlog of this source is skipped and no more than that, and so it is in the common timeline, where the way back leads.
  await page.getByRole("button", { name: "Skip to newest" }).click();
  await expect(page.getByRole("button", { name: "Undo" })).toBeVisible();
  await page.goBack();
  await expect(title(page)).toHaveText("All");
  await expect(page.locator(".card:not(.seen) .headline").first()).toHaveText("News 3");
  expect((await reader.unseen()).every((headline) => headline.startsWith("News"))).toBe(true);

  await page.goto(`${reader.url}/source/${news}`);
  await expect(title(page)).toHaveText("News");
});

test("a search in the timeline of a source keeps to it, and the name of a source ends a search", async ({
  page,
  reader,
}) => {
  const news = reader.source("Morning news");
  reader.entries(news, 2);
  reader.entries(reader.source("Evening news"), 2);
  await page.goto(`${reader.url}/source/${news}?q=news`);
  await expect(headlines(page)).toHaveText(["Morning news 2", "Morning news 1"]);

  await page.goto(`${reader.url}/?q=news`);
  await expect(headlines(page)).toHaveCount(4);
  await sourceOf(page, "Morning news 2").click();
  await expect(page).toHaveURL(`${reader.url}/source/${news}`);
  await expect(headlines(page)).toHaveText(["Morning news 1", "Morning news 2"]);
  await page.goBack();
  await expect(headlines(page)).toHaveCount(4);
  await expect(page.locator("#search input").first()).toHaveValue("news");
});

test("the list of sources leads to their timelines, and is as before on the way back", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  for (let n = 10; n < 50; n++) reader.source(`Channel ${n}`, photo);
  for (let n = 10; n < 15; n++) reader.source(`Blog ${n}`);
  await page.goto(`${reader.url}/sources`);
  const names = page.locator("section .name");
  await expect(names).toHaveCount(45);
  await page.getByLabel("Words of a source").fill("channel");
  await page.getByLabel("Sources of the folder").selectOption("Photo");
  await expect(names).toHaveCount(40);
  const channel = page.getByRole("link", { name: "Channel 45", exact: true });
  await channel.scrollIntoViewIfNeeded();
  const height = async () => Math.round((await channel.boundingBox())!.y);
  const before = await height();

  await channel.click();
  await expect(title(page)).toHaveText("Channel 45");
  await expect(page.locator(".end")).toHaveText(/^Nothing has come yet\. [^.]+\.$/);
  await page.goBack();
  await expect(names).toHaveCount(40);
  await expect(page.getByLabel("Words of a source")).toHaveValue("channel");
  await expect.poll(height).toBe(before);

  // The link of the side panel opens the whole list.
  await page.locator("#menu").getByRole("link", { name: "Sources", exact: true }).click();
  await expect(names).toHaveCount(45);
});

test("a source that is gone has no timeline", async ({ page, reader }) => {
  const news = reader.source("News");
  reader.entries(news, 1);
  reader.entries(reader.source("Blog"), 1);
  await page.goto(reader.url);
  const bookmarks = page.getByRole("button", { name: "Bookmark", exact: true });
  await expect(bookmarks).toHaveCount(2);
  for (const bookmark of await bookmarks.all()) await bookmark.click();
  await page.getByRole("link", { name: "Sources", exact: true }).click();
  await page.getByRole("button", { name: "Edit News" }).click();
  for (let press = 0; press < 2; press++) await page.getByRole("button", { name: "Remove" }).click();
  await expect(page.locator(".item")).toHaveCount(1);

  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(page.locator("a.source")).toHaveText(["Blog"]);
  await expect(page.locator("span.source")).toHaveText(["News"]);
  await page.goto(`${reader.url}/source/${news}`);
  await expect(page).toHaveURL(`${reader.url}/`);
  await expect(title(page)).toHaveText("All");
});

test("the timeline of a source has a look of its own", async ({ page, reader }) => {
  const news = reader.source("News");
  reader.entries(news, 2);
  await page.goto(`${reader.url}/source/${news}`);
  const look = page.getByRole("button", { name: /^Look: / });
  await giveLook(page, "tiles");
  await expect(page.locator(".cards.tiles")).toBeVisible();
  await page.locator("#folders a", { hasText: "All" }).click();
  await expect(look).toHaveAccessibleName("Look: list");
  await sourceOf(page, "News 1").click();
  await expect(look).toHaveAccessibleName("Look: tiles");
});

test("a finger has room on the name of a source, and the headline keeps its own", async ({ reader }) => {
  const news = reader.source("News");
  reader.entries(news, 2);
  for (const look of ["compact", "small", "pictures"]) {
    const phone = await reader.device({ viewport: { width: 393, height: 852 }, hasTouch: true });
    await phone.addInitScript((all) => localStorage.setItem("looks", JSON.stringify({ all, own: {} })), look);
    await phone.goto(reader.url);
    const card = phone.locator(".card").first();
    const [source, headline] = [card.locator(".source"), card.locator(".headline")];
    const name = (await source.boundingBox())!;
    expect(name.height, look).toBeGreaterThanOrEqual(32);
    const words = (await headline.boundingBox())!;
    const at = (x: number, y: number) => phone.evaluate(([x, y]) => document.elementFromPoint(x, y)?.className, [x, y]);
    expect(await at(words.x + 4, words.y + words.height - 5), look).toBe("headline");
    await source.tap();
    await expect(phone).toHaveURL(`${reader.url}/source/${news}`);
  }
});

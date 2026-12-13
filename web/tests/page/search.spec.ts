import type { Page } from "@playwright/test";
import { expect, test } from "./reader.js";

const field = (page: Page) => page.getByRole("textbox", { name: "Search headlines" });
const found = (page: Page) => page.locator(".card .headline");
const past = (page: Page) => page.getByRole("checkbox", { name: "Past entries" });
const clear = (page: Page) => page.getByRole("button", { name: "Clear the search" });
const link = (page: Page, name: RegExp) => page.locator("#menu nav").getByRole("link", { name });
/** The headlines from the last one to the first, as the search shows them. */
const back = (title: string, from: number, to: number) =>
  Array.from({ length: from - to + 1 }, (_, n) => `${title} ${from - n}`);

test("the reader searches the timeline by typing, and it comes back as it was", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 40, 10);
  reader.entries(reader.source("Photo story"), 4, 1);
  await page.goto(reader.url);
  const line = page.locator(".mark");
  await expect(line).toBeVisible();
  const before = await line.boundingBox();

  // The beginning of a word is enough, and what is found stands with the newest first.
  await field(page).pressSequentially("sto");
  await expect(found(page)).toHaveText(back("Photo story", 4, 1));
  await expect(page.locator(".card.seen .headline")).toHaveText(["Photo story 1"]);
  await expect(page).toHaveURL(`${reader.url}/?q=sto`);
  // All of it and the end are on the screen, and nothing of it is marked as seen.
  await expect(line).toHaveCount(0);
  await page.mouse.move(600, 400);
  await page.mouse.wheel(0, 600);
  expect(await reader.unseen()).toHaveLength(33);

  await field(page).fill("story 2");
  await expect(found(page)).toHaveText(["Photo story 2"]);
  await field(page).fill("nothing of this");
  await expect(found(page)).toHaveCount(0);
  await expect(page.locator(".end")).toHaveText("Nothing found");

  await clear(page).click();
  await expect(line).toBeVisible();
  expect(await line.boundingBox()).toEqual(before);
  await expect(page).toHaveURL(`${reader.url}/`);
  await expect(field(page)).toHaveValue("");
  await expect(field(page)).toBeFocused();
  await expect(past(page)).toBeHidden();
  expect(await reader.unseen()).toHaveLength(33);
});

test("a search stays in its folder and its tag, and goes along to another", async ({ page, reader }) => {
  const [tech, photo] = [reader.folder("Tech"), reader.folder("Photo")];
  const clip = reader.source("Camera clip", tech);
  reader.tag(clip, "YouTube");
  for (const source of [clip, reader.source("Camera news", tech), reader.source("Camera story", photo)]) {
    reader.entries(source, 1);
  }
  await page.goto(`${reader.url}/folder/${tech}`);
  await field(page).fill("camera");
  await expect(found(page)).toHaveText(["Camera news 1", "Camera clip 1"]);
  await link(page, /^YouTube/).click();
  await expect(found(page)).toHaveText(["Camera clip 1"]);
  await expect(page).toHaveURL(`${reader.url}/folder/${tech}?tag=YouTube&q=camera`);
  await link(page, /^YouTube/).click();
  await link(page, /^Photo/).click();
  await expect(found(page)).toHaveText(["Camera story 1"]);
  await link(page, /^All/).click();
  await expect(found(page)).toHaveText(["Camera story 1", "Camera news 1", "Camera clip 1"]);

  // The address names the search: it is come back to, and opens with the page.
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(field(page)).toBeHidden();
  await page.goBack();
  await expect(field(page)).toHaveValue("camera");
  await expect(found(page)).toHaveCount(3);
  await page.reload();
  await expect(field(page)).toHaveValue("camera");
  await expect(found(page)).toHaveCount(3);
  // A view that is not a timeline ends it.
  await page.getByRole("link", { name: "Sources" }).click();
  await link(page, /^All/).click();
  await expect(page.locator(".card")).toHaveCount(3);
  await expect(field(page)).toHaveValue("");
});

test("the reader leaves the past entries out of the search", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 5, 3);
  reader.entries(reader.source("Old story"), 2, 2);
  // The page opens with the search: a timeline that the screen holds would mark the entries as seen.
  await page.goto(`${reader.url}/?q=news`);
  await expect(past(page)).toBeChecked();
  await expect(found(page)).toHaveText(back("News", 5, 1));
  await past(page).uncheck();
  await expect(found(page)).toHaveText(back("News", 5, 4));
  await field(page).fill("story");
  await expect(page.locator(".end")).toHaveText("Nothing found among the unseen entries");

  // The device keeps the choice.
  await page.reload();
  await expect(past(page)).not.toBeChecked();
  await past(page).check();
  await expect(found(page)).toHaveText(back("Old story", 2, 1));
});

test("what is found comes page by page, in the look of the timeline", async ({ page, reader }) => {
  const news = reader.source("News");
  reader.entries(news, 60, 60);
  reader.pictures(news);
  await page.goto(`${reader.url}/?q=news`);
  await expect(found(page)).toHaveText(back("News", 60, 11));
  // "More" from the keyboard goes on from the first entry that it brings.
  await page.getByRole("button", { name: "More" }).focus();
  await page.keyboard.press("Enter");
  await expect(found(page)).toHaveText(back("News", 60, 1));
  await expect(found(page).nth(50)).toBeFocused();
  await expect(page.getByRole("button", { name: "More" })).toHaveCount(0);

  await page.getByRole("button", { name: "Pictures" }).click();
  await expect(page.locator(".card.pictures")).toHaveCount(60);
  await clear(page).click();
  await expect(page.locator(".mark")).toBeAttached();
  await expect(page.locator(".card.pictures").first()).toBeVisible();
});

test("an answer that comes too late gives way to the one after it", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 2);
  reader.entries(reader.source("Story"), 2);
  let letGo = () => {};
  const held = new Promise<void>((done) => (letGo = done));
  await page.route(/api\/search\?q=news/, async (route) => {
    await held;
    await route.continue();
  });
  await page.goto(reader.url);
  await field(page).fill("news");
  await page.waitForRequest(/q=news/);
  await field(page).fill("story");
  await expect(found(page)).toHaveText(["Story 2", "Story 1"]);
  const late = page.waitForResponse(/q=news/);
  letGo();
  await late;
  await expect(found(page)).toHaveText(["Story 2", "Story 1"]);
});

test("a search that the server refuses says why", async ({ page, reader }) => {
  await page.goto(reader.url);
  await field(page).fill("a".repeat(201));
  await expect(page.locator(".end")).toHaveText("Failed: the search is too long");
});

test("on a phone a button opens the field, and the bar keeps to one line", async ({ reader }) => {
  reader.entries(reader.source("News"), 60, 30);
  const phone = await reader.device({ viewport: { width: 375, height: 667 }, hasTouch: true });
  await phone.goto(reader.url);
  const open = phone.getByRole("button", { name: "Search", exact: true });
  const newest = phone.getByRole("button", { name: "Skip to newest" });
  const height = () => phone.locator("#bar").evaluate((bar) => bar.getBoundingClientRect().height);
  await expect(newest).toBeVisible();
  await expect(field(phone)).toBeHidden();
  const line = await height();
  expect(line).toBeLessThan(70);

  await phone.mouse.wheel(0, -400);
  await expect(phone.getByRole("button", { name: "Read from here" })).toBeVisible();
  expect(await height()).toBe(line);

  await open.tap();
  await expect(field(phone)).toBeFocused();
  await expect(newest).toBeHidden();
  expect(await height()).toBe(line);
  await field(phone).fill("news 7");
  await expect(found(phone)).toHaveText(["News 7"]);
  await expect(past(phone)).toBeVisible();
  expect(await height()).toBe(line);
  expect(await phone.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);

  // The keyboard goes when the reader is done with typing, and the search stays.
  await phone.keyboard.press("Enter");
  await expect(field(phone)).not.toBeFocused();
  await expect(field(phone)).toBeVisible();
  await clear(phone).tap();
  await expect(field(phone)).toBeHidden();
  await expect(newest).toBeVisible();
  await expect(phone.locator(".mark")).toBeVisible();
  // Left empty, the field closes by itself.
  await open.tap();
  await field(phone).blur();
  await expect(open).toBeVisible();
});

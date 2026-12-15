import type { Page } from "@playwright/test";
import { expect, test } from "./reader.js";

const field = (page: Page) => page.getByRole("textbox", { name: "Headline or source" });
const found = (page: Page) => page.locator(".card .headline");
const past = (page: Page) => page.getByRole("checkbox", { name: "Past entries" });
const clear = (page: Page) => page.getByRole("button", { name: "Clear the search" });
/** The line under the cards that tells how the search has gone. */
const status = (page: Page) => page.locator("#main").getByRole("status");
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
  await expect(status(page)).toHaveText("Nothing found");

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
  await expect(status(page)).toHaveText("No headlines found among the unseen entries");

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
  await expect(status(page)).toHaveText("The newest 50");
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

test("a change of the look keeps the place among what is found", async ({ page, reader }) => {
  const news = reader.source("News");
  reader.entries(news, 60, 60);
  reader.pictures(news);
  await page.goto(`${reader.url}/?q=news`);
  await expect(found(page)).toHaveCount(50);
  /** The headline of the first card that has not passed the top edge. */
  const top = () =>
    page.evaluate(() => {
      const edge = document.querySelector("#bar")!.getBoundingClientRect().bottom;
      const cards = [...document.querySelectorAll(".card")];
      return cards.find((card) => card.getBoundingClientRect().bottom > edge)!.querySelector(".headline")!.textContent;
    });
  /** How far under the edge the card with the headline begins. */
  const under = (headline: string) =>
    page.evaluate((sought) => {
      const edge = document.querySelector("#bar")!.getBoundingClientRect().bottom;
      const cards = [...document.querySelectorAll(".card")];
      const card = cards.find((one) => one.querySelector(".headline")!.textContent === sought)!;
      return Math.round(card.getBoundingClientRect().top - edge);
    }, headline);

  await page.evaluate(() => window.scrollTo(0, 1000));
  for (const pictures of ["true", "false"]) {
    const read = await top();
    await page.getByRole("button", { name: "Pictures" }).click();
    await expect(page.getByRole("button", { name: "Pictures" })).toHaveAttribute("aria-pressed", pictures);
    expect(await under(read), read).toBeGreaterThanOrEqual(0);
    expect(await under(read), read).toBeLessThan(30);
    // Into the middle of a tile, which is higher than a row.
    if (pictures === "true") await page.evaluate(() => window.scrollBy(0, 150));
  }
});

test("a new search gives up the one before it, and what stands under its cards", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 60, 60);
  reader.entries(reader.source("Story"), 2);
  let letGo = () => {};
  const held = new Promise<void>((done) => (letGo = done));
  await page.route(/api\/search\?q=(st|story)&/, async (route) => {
    await held;
    await route.continue().catch(() => {});
  });
  const more = page.getByRole("button", { name: "More" });
  await page.goto(`${reader.url}/?q=news`);
  await expect(more).toBeVisible();

  await field(page).fill("st");
  await page.waitForRequest(/q=st&/);
  // The cards stay until the answer, and the button that would go on with them does not.
  await expect(found(page)).toHaveCount(50);
  await expect(more).toHaveCount(0);
  await expect(status(page)).toHaveText("Waiting for the server");

  const given = page.waitForEvent("requestfailed", (request) => /q=st&/.test(request.url()));
  await field(page).fill("story");
  await given;
  await page.waitForRequest(/q=story&/);
  letGo();
  await expect(found(page)).toHaveText(["Story 2", "Story 1"]);
  await expect(status(page)).toHaveText("2 found");
});

test("a search waits for the reports before it", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 60);
  let letGo = () => {};
  const held = new Promise<void>((done) => (letGo = done));
  await page.route("**/api/seen", async (route) => {
    await held;
    await route.continue();
  });
  await page.goto(reader.url);
  await expect(page.locator(".card")).toHaveCount(60);
  const report = page.waitForRequest("**/api/seen");
  await page.locator("#main").hover();
  await page.mouse.wheel(0, 600);
  const passed = ((await report).postDataJSON() as { ids: number[] }).ids.length;

  let asked = false;
  page.on("request", (request) => (asked ||= request.url().includes("/api/search")));
  await field(page).fill("news");
  await expect(status(page)).toHaveText("Waiting for the server");
  expect(asked).toBe(false);
  letGo();
  await expect(found(page)).toHaveCount(50);
  // The search shows the newest, and "More" the ones that have passed the top edge.
  await page.getByRole("button", { name: "More" }).click();
  await expect(found(page)).toHaveCount(60);
  expect(await page.locator(".card.seen").count()).toBeGreaterThanOrEqual(passed);
});

test("a word that gives way to another one leaves the timeline under it unseen", async ({ page, reader }) => {
  // The screen holds the whole timeline of the folder.
  const life = reader.folder("Life");
  reader.entries(reader.source("News", life), 7);
  await page.goto(`${reader.url}/folder/${life}?q=news`);
  await expect(found(page)).toHaveCount(7);
  await field(page).press("ControlOrMeta+a");
  await page.keyboard.press("Backspace");
  await expect(page).toHaveURL(`${reader.url}/folder/${life}`);
  await expect(page.locator(".end")).toHaveText("Nothing more has come");
  await field(page).pressSequentially("news");
  await expect(status(page)).toHaveText("7 found");
  await expect(page.locator(".card.seen")).toHaveCount(0);
  await clear(page).click();
  await expect(page.locator(".end")).toHaveText("Nothing more has come");
  expect(await reader.unseen()).toHaveLength(7);

  // Out of the field the reader sees the timeline.
  await field(page).press("Escape");
  await expect(field(page)).not.toBeFocused();
  await expect.poll(() => reader.unseen()).toHaveLength(0);
});

test("a letter typed while the timeline comes back stays in the field", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 3);
  await page.goto(`${reader.url}/`);
  await field(page).fill("news");
  await expect(status(page)).toHaveText("3 found");
  // Before the browser has gone back.
  await clear(page).evaluate((button: HTMLButtonElement) => {
    button.click();
    const field = document.querySelector<HTMLInputElement>("#search input")!;
    field.value = "news 2";
    field.dispatchEvent(new InputEvent("input", { bubbles: true }));
  });
  await expect(found(page)).toHaveText(["News 2"]);
  await expect(field(page)).toHaveValue("news 2");
});

test("the way back ends a search", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 60, 30);
  await page.goto(`${reader.url}/bookmarks`);
  await link(page, /^All/).click();
  await field(page).pressSequentially("news 7");
  await expect(found(page)).toHaveText(["News 7"]);
  await page.goBack();
  await expect(page.locator(".mark")).toBeVisible();
  await expect(field(page)).toHaveValue("");
  await page.goForward();
  await expect(found(page)).toHaveText(["News 7"]);

  // The search that the reader ends leaves no step behind.
  await clear(page).click();
  await expect(page.locator(".mark")).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(`${reader.url}/bookmarks`);
});

test("the field has room beside a long title, and keeps its place while the reader types", async ({ reader }) => {
  const music = reader.folder("Music making");
  const channel = reader.source("Channel", music);
  reader.tag(channel, "YouTube");
  reader.entries(channel, 60, 30);
  const address = `${reader.url}/folder/${music}?tag=YouTube`;

  const mac = await reader.device({ viewport: { width: 1130, height: 800 } });
  await mac.goto(address);
  await expect(mac.getByRole("button", { name: "Skip to newest" })).toBeVisible();
  const place = async () => (await field(mac).boundingBox())!.x;
  const before = await place();
  await field(mac).pressSequentially("c");
  await expect(past(mac)).toBeVisible();
  expect(await place()).toBe(before);
  await expect(found(mac)).toHaveCount(50);
  expect(await place()).toBe(before);

  const mini = await reader.device({ viewport: { width: 744, height: 1133 }, hasTouch: true });
  await mini.goto(address);
  await mini.getByRole("button", { name: "Search", exact: true }).tap();
  await field(mini).fill("channel");
  await expect(found(mini)).toHaveCount(50);
  expect((await field(mini).boundingBox())!.width).toBeGreaterThan(150);
  expect(await mini.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
});

test("a search that the server refuses says why", async ({ page, reader }) => {
  await page.goto(reader.url);
  await field(page).fill("a".repeat(201));
  await expect(status(page)).toHaveText("Failed: the search is too long");
});

test("on a phone a button opens the field in the bar at the lower edge", async ({ reader }) => {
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
  const below = () => phone.locator("#bar").evaluate((bar) => window.innerHeight - bar.getBoundingClientRect().bottom);
  expect(await below()).toBe(0);

  // WebKit lets a wheel that no move of the mouse has come before go by.
  await phone.mouse.move(200, 300);
  await phone.mouse.wheel(0, -400);
  await expect(phone.getByRole("button", { name: "Read from here" })).toBeVisible();

  await open.tap();
  await expect(field(phone)).toBeFocused();
  await expect(newest).toBeHidden();
  expect(await height()).toBe(line);
  await field(phone).fill("news 7");
  await expect(found(phone)).toHaveText(["News 7"]);
  await expect(past(phone)).toBeVisible();
  expect(await height()).toBe(line);
  expect(await below()).toBe(0);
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

test("a search finds sources by their names, and leads to their timelines", async ({ page, reader }) => {
  const [world, photo] = [reader.folder("World"), reader.folder("Photo")];
  const bbc = reader.source("BBC News", world);
  reader.entries(bbc, 3);
  reader.entries(reader.source("Lens news", photo), 2);
  reader.source("Quiet blog", world);
  for (let n = 1; n <= 7; n++) reader.source(`Magazine ${n}`, photo);
  const places = page.getByRole("navigation", { name: "Sources found" });
  const names = places.locator(".view");

  // The page opens with a search: a timeline that the screen holds would mark the entries as seen.
  await page.goto(`${reader.url}/?q=b`);
  await expect(names).toHaveText(["BBC News", "Quiet blog"]);
  await field(page).fill("new");
  await expect(names).toHaveText(["BBC News", "Lens news"]);
  await expect(places.locator(".count")).toHaveText(["3", "2"]);
  await expect(found(page)).toHaveCount(5);
  // The headlines go with the folder, and so do the sources.
  await link(page, /^World/).click();
  await expect(names).toHaveText(["BBC News"]);
  await expect(found(page)).toHaveCount(3);

  await field(page).fill("quiet");
  await expect(names).toHaveText(["Quiet blog"]);
  await expect(status(page)).toHaveText("No headlines found");
  await field(page).fill("nothing");
  await expect(status(page)).toHaveText("Nothing found");
  await expect(places).toBeHidden();

  await link(page, /^All/).click();
  await field(page).fill("magazine");
  await expect(names).toHaveText([1, 2, 3, 4, 5].map((n) => `Magazine ${n}`));
  await expect(places).toContainText("and 2 more");

  await field(page).fill("bbc");
  await expect(names).toHaveText(["BBC News"]);
  await places.getByRole("link", { name: "BBC News, 3 unseen" }).click();
  await expect(page).toHaveURL(`${reader.url}/source/${bbc}`);
  await expect(page.locator("#title")).toHaveText("BBC News");
  await expect(field(page)).toHaveValue("");
  await page.goBack();
  await expect(names).toHaveText(["BBC News"]);
  // The address of a search opens with its sources as well.
  await page.reload();
  await expect(names).toHaveText(["BBC News"]);
});

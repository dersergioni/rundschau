import type { Page } from "@playwright/test";
import { expect, test } from "./reader.js";

/** The links of the side panel to the timelines, each with the number of its unseen entries. */
const counted = (page: Page) =>
  page.locator("#menu a:has(.count)").evaluateAll((links) =>
    links.map((a) =>
      [...a.children]
        .map((part) => part.textContent)
        .join(" ")
        .trim(),
    ),
  );
const link = (page: Page, name: RegExp) => page.locator("#menu nav").getByRole("link", { name });

test("each link tells how many unseen entries wait behind it", async ({ page, reader }) => {
  const music = reader.folder("Music");
  reader.folder("Photo");
  const clip = reader.source("Clip", music);
  const lecture = reader.source("Lecture");
  reader.entries(clip, 40, 10);
  reader.entries(reader.source("Album", music), 2);
  reader.entries(lecture, 5);
  for (const source of [clip, lecture]) reader.tag(source, "YouTube");
  reader.tag(lecture, "Talks");

  await page.goto(reader.url);
  await expect.poll(() => counted(page)).toEqual(["All 37", "Default 5", "Music 32", "Photo", "Talks 5", "YouTube 35"]);
  await expect(link(page, /^Music, 32 unseen$/)).toBeVisible();

  // A tag keeps the folder, and a folder the tag: each is counted as the view that it opens.
  await link(page, /^Music/).click();
  await expect.poll(() => counted(page)).toEqual(["All 37", "Default 5", "Music 32", "Photo", "Talks", "YouTube 30"]);
  await link(page, /^YouTube/).click();
  await expect.poll(() => counted(page)).toEqual(["All 35", "Default 5", "Music 30", "Photo", "Talks", "YouTube 30"]);

  await page.getByRole("button", { name: "Skip to newest" }).click();
  await expect.poll(() => counted(page)).toEqual(["All 5", "Default 5", "Music", "Photo", "Talks", "YouTube"]);
  await page.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => counted(page)).toEqual(["All 35", "Default 5", "Music 30", "Photo", "Talks", "YouTube 30"]);
});

test("the numbers follow the scrolling", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 60);
  await page.goto(reader.url);
  await expect.poll(() => counted(page)).toEqual(["All 60", "Default 60"]);
  await page.locator("#main").hover();
  await page.mouse.wheel(0, 600);
  await expect.poll(async () => (await reader.unseen()).length).toBeLessThan(60);
  await expect
    .poll(async () => {
      const left = (await reader.unseen()).length;
      return (await counted(page)).join() === `All ${left},Default ${left}`;
    })
    .toBe(true);
});

test("what comes while the page is open is counted, and at the end it waits for the reader", async ({
  page,
  reader,
}) => {
  await page.clock.install();
  reader.entries(reader.source("News"), 3);
  await page.goto(reader.url);
  const end = page.locator(".end");
  await expect(end).toHaveText("Nothing more has come");
  await expect.poll(() => counted(page)).toEqual(["All", "Default"]);

  reader.entries(reader.source("Late"), 2);
  await page.clock.runFor(15_000);
  await expect.poll(() => counted(page)).toEqual(["All 2", "Default 2"]);
  const more = end.getByRole("button", { name: "More has come" });
  await expect(more).toBeVisible();
  expect(await reader.unseen()).toHaveLength(2);

  await more.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator(".card")).toHaveCount(5);
  await expect(page.locator(".card .headline").nth(3)).toBeFocused();
  await expect(end).toHaveText("Nothing more has come");
  await expect.poll(() => counted(page)).toEqual(["All", "Default"]);
});

test("what comes joins below the screen while the reader is on the way there", async ({ page, reader }) => {
  await page.clock.install();
  reader.entries(reader.source("News"), 40);
  await page.goto(reader.url);
  await expect(page.locator(".card")).toHaveCount(40);
  reader.entries(reader.source("Late"), 2);
  await page.clock.runFor(15_000);
  await expect(page.locator(".card")).toHaveCount(42);
  await expect.poll(() => counted(page)).toEqual(["All 42", "Default 42"]);
});

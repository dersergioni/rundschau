import type { Page } from "@playwright/test";
import { expect, test } from "./reader.js";

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const headlines = (page: Page) => page.locator(".card .headline");
const tags = (page: Page) => page.locator("#tags nav a");
const tagNames = (page: Page) => page.locator("#tags nav .view");
const folder = (page: Page, name: string) => page.locator("#folders nav a").filter({ hasText: name });

test("a tag narrows the timeline on the screen until a second press takes it away", async ({ page, reader }) => {
  const music = reader.folder("Music");
  const clip = reader.source("Clip", music);
  const lecture = reader.source("Lecture");
  // More than a screen of them, so that they wait to be skipped.
  reader.entries(clip, 40);
  reader.entries(reader.source("Album", music), 1);
  reader.entries(lecture, 1);
  reader.tag(clip, "YouTube");
  reader.tag(lecture, "YouTube");
  reader.tag(lecture, "Talks");

  await page.goto(reader.url);
  await expect(tagNames(page)).toHaveText(["Talks", "YouTube"]);
  await tags(page).filter({ hasText: "YouTube" }).click();
  await expect(page).toHaveURL(`${reader.url}/?tag=YouTube`);
  await expect(page.locator("#title")).toHaveText("All · YouTube");
  await expect(page).toHaveTitle("All · YouTube");
  await expect(headlines(page)).toHaveCount(41);
  await expect(headlines(page).last()).toHaveText("Lecture 1");

  // Another folder keeps the tag, and what is skipped is what the narrowed view shows.
  await folder(page, "Music").click();
  await expect(page).toHaveURL(`${reader.url}/folder/${music}?tag=YouTube`);
  await expect(page.locator("#title")).toHaveText("Music · YouTube");
  await expect(tags(page).filter({ hasText: "YouTube" })).toHaveAttribute("aria-current", "true");
  await expect(headlines(page)).toHaveCount(40);
  await button(page, "Skip to newest").click();
  await expect(page.locator(".card:not(.seen)")).toHaveCount(0);
  expect(await reader.unseen()).toEqual(["Album 1", "Lecture 1"]);

  await tags(page).filter({ hasText: "YouTube" }).click();
  await expect(page).toHaveURL(`${reader.url}/folder/${music}`);
  await expect(page.locator("#title")).toHaveText("Music");
  await expect(headlines(page)).toHaveCount(41);
  await expect(headlines(page).last()).toHaveText("Album 1");
});

test("a tag leaves in the folders the sources that carry it, and stays from source to source", async ({
  page,
  reader,
}) => {
  const music = reader.folder("Music");
  const [clip, live] = [reader.source("Clip", music), reader.source("Live", music)];
  reader.entries(clip, 40);
  reader.entries(live, 2);
  reader.entries(reader.source("Album", music), 5);
  reader.source("News");
  for (const source of [clip, live]) reader.tag(source, "YouTube");
  const leaves = page.locator("#folders .leaves .view");
  const youtube = tags(page).filter({ hasText: "YouTube" });
  const counts = page.locator("#folders nav[aria-label=Folders] .count");

  await page.goto(reader.url);
  await button(page, "Sources of Music").click();
  await expect(leaves).toHaveText(["Album", "Clip", "Live"]);
  await expect(counts).toHaveText(["", "47", "5", "40", "2"]);
  await youtube.click();
  await expect(leaves).toHaveText(["Clip", "Live"]);
  await expect(counts).toHaveText(["", "42", "40", "2"]);
  // No source of this folder carries the tag.
  await expect(button(page, "Sources of Default")).toHaveCount(0);

  await page.getByRole("link", { name: /^Live,/ }).click();
  await expect(page).toHaveURL(`${reader.url}/source/${live}?tag=YouTube`);
  await expect(page.locator("#title")).toHaveText("Live");
  await expect(youtube).toHaveAttribute("aria-current", "true");
  await expect(leaves).toHaveText(["Clip", "Live"]);
  await expect(headlines(page)).toHaveText(["Live 1", "Live 2"]);

  // Without the tag the source stays on the screen.
  await youtube.click();
  await expect(page).toHaveURL(`${reader.url}/source/${live}`);
  await expect(leaves).toHaveText(["Album", "Clip", "Live"]);
  await expect(headlines(page)).toHaveText(["Live 1", "Live 2"]);

  // The name of a source on a card keeps the tag as well, and a tag that the source does not carry goes.
  await youtube.click();
  await expect(page).toHaveURL(`${reader.url}/?tag=YouTube`);
  await page.locator("a.source", { hasText: "Clip" }).first().click();
  await expect(page).toHaveURL(`${reader.url}/source/${clip}?tag=YouTube`);
  await page.goto(`${reader.url}/source/${clip}?tag=Talks`);
  await expect(page).toHaveURL(`${reader.url}/source/${clip}`);
  await expect(headlines(page).first()).toHaveText("Clip 1");
});

test("a source gets its tags and loses them in the list of sources", async ({ page, reader }) => {
  reader.tag(reader.source("Lecture"), "YouTube");
  reader.source("Clip");
  await page.goto(`${reader.url}/sources`);
  await expect(page.locator(".item").filter({ hasText: "Lecture" })).toContainText("tags: YouTube");

  // The tags of the reader are switches of the picked source.
  await button(page, "Edit Clip").click();
  const youtube = page.getByRole("button", { name: "YouTube", exact: true });
  await expect(youtube).toHaveAttribute("aria-pressed", "false");
  await youtube.focus();
  await page.keyboard.press("Enter");
  await expect(youtube).toHaveAttribute("aria-pressed", "true");
  await expect(youtube).toBeFocused();

  const field = page.getByLabel("New tag of the source");
  await field.fill("Live, loud");
  await page.keyboard.press("Enter");
  await expect(page.locator(".item .note")).toHaveText("Failed: a tag has no comma");
  await expect(field).toHaveValue("Live, loud");
  await field.fill("Live");
  await page.keyboard.press("Enter");
  await expect(field).toHaveValue("");
  await expect(field).toBeFocused();
  await expect(page.locator(".tags [aria-pressed=true]")).toHaveText(["Live", "YouTube"]);
  await expect(tagNames(page)).toHaveText(["Live", "YouTube"]);

  await youtube.click();
  await expect(youtube).toHaveAttribute("aria-pressed", "false");
  await button(page, "Done").click();
  await expect(page.locator(".item").filter({ hasText: "Clip" })).toContainText("tags: Live");
});

test("two tags that are pressed one after the other both hold", async ({ page, reader }) => {
  const lecture = reader.source("Lecture");
  reader.tag(lecture, "Talks");
  reader.tag(lecture, "YouTube");
  reader.source("Clip");
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit Clip").click();
  // The second press comes before the answer to the first.
  await page.route("**/tags", async (route) => {
    await new Promise((done) => setTimeout(done, 300));
    await route.continue();
  });
  const talks = page.locator(".tags").getByRole("button", { name: "Talks" });
  const youtube = page.locator(".tags").getByRole("button", { name: "YouTube" });
  await talks.click();
  await youtube.click();
  await expect(talks).toHaveAttribute("aria-pressed", "true");
  await expect(youtube).toHaveAttribute("aria-pressed", "true");
  await page.reload();
  await expect(page.locator(".item").filter({ hasText: "Clip" })).toContainText("tags: Talks, YouTube");
});

test("a tag that no source carries any more stops narrowing the timeline", async ({ page, reader }) => {
  const lecture = reader.source("Lecture");
  reader.entries(lecture, 1);
  reader.entries(reader.source("Clip"), 1);
  reader.tag(lecture, "Talks");
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit Lecture").click();
  await button(page, "Talks").click();
  await expect(tags(page)).toHaveCount(0);

  await page.goto(`${reader.url}/?tag=Talks`);
  await expect(page).toHaveURL(`${reader.url}/`);
  await expect(headlines(page)).toHaveText(["Lecture 1", "Clip 1"]);
});

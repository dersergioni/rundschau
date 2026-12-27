import type { Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { expect, test } from "./reader.js";

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
/** The titles of the sources that stand under a folder. */
const under = (page: Page, folder: string) =>
  page
    .locator("section")
    .filter({ has: page.getByRole("heading", { name: folder, exact: true }) })
    .locator(".name");

test("the list of sources tells when the server last fetched and last copied its database", async ({
  page,
  reader,
}) => {
  // The feed was fetched when it was added, and the database is copied when
  // the server starts. A time of today is shown as a clock.
  reader.source("News");
  await expect(async () => {
    await page.goto(`${reader.url}/sources`);
    await expect(page.locator(".health")).toHaveText(/^Last round of fetching: \d\d:\d\d\. Last backup: \d\d:\d\d\.$/, {
      timeout: 1000,
    });
  }).toPass();
});

test("the sources stand under their folders", async ({ page, reader }) => {
  reader.source("News");
  reader.source("Photo story", reader.folder("Photo"));
  await page.goto(`${reader.url}/sources`);
  await expect(page).toHaveTitle("Sources - rundschau");
  await expect(under(page, "Default")).toHaveText(["News"]);
  await expect(under(page, "Photo")).toHaveText(["Photo story"]);
});

test("words, a folder and a tag narrow the list of sources", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  const [channel, story] = [reader.source("Camera channel", photo), reader.source("Photo story", photo)];
  for (const source of [channel, reader.source("Lecture")]) reader.tag(source, "YouTube");
  reader.tag(story, "Daily");
  reader.source("News");
  await page.goto(`${reader.url}/sources`);
  const names = page.locator("section .name");
  const [words, folder, tag] = ["Words of a source", "Sources of the folder", "Sources with the tag"].map((label) =>
    page.getByLabel(label),
  );
  const count = page
    .locator(".sources")
    .getByRole("status")
    .filter({ hasText: /^\d+( of \d+)?$/ });
  await expect(count).toHaveText("4");

  await tag.selectOption("YouTube");
  await expect(names).toHaveText(["Lecture", "Camera channel"]);
  await expect(count).toHaveText("2 of 4");
  await folder.selectOption("Photo");
  await expect(names).toHaveText(["Camera channel"]);
  await expect(page.getByRole("heading", { name: "Default" })).toHaveCount(0);
  await folder.selectOption("All folders");
  await tag.selectOption("No tag");
  await expect(names).toHaveText(["News"]);
  await tag.selectOption("All tags");

  // Each word is in the title, the address or a tag.
  await words.fill("youtube CAM");
  await expect(names).toHaveText(["Camera channel"]);
  await words.fill("example.org/photo");
  await expect(names).toHaveText(["Photo story"]);
  await words.fill("nothing");
  await expect(count).toHaveText("0 of 4");
  await words.press("Escape");
  await expect(count).toHaveText("4");

  // The list stays narrowed while a source in it changes, and the row stays until the reader is done with it.
  await tag.selectOption("Daily");
  await button(page, "Edit Photo story").click();
  await button(page, "Daily").click();
  await expect(button(page, "Daily")).toHaveCount(0);
  await button(page, "Done").click();
  await expect(tag).toHaveValue("");
  await expect(count).toHaveText("4");
});

test("the name of a folder stays in sight over its sources", async ({ reader }) => {
  for (let n = 10; n < 40; n++) reader.source(`Source ${n}`);
  // A Mac, an iPad, whose bar is higher for a finger, and an iPhone.
  for (const [width, height, hasTouch] of [
    [1130, 800, false],
    [1180, 820, true],
    [393, 852, true],
  ] as const) {
    const screen = await reader.device({ viewport: { width, height }, hasTouch });
    await screen.goto(`${reader.url}/sources`);
    await button(screen, "Edit Source 30").scrollIntoViewIfNeeded();
    await screen.evaluate(() => document.querySelector(".item:last-child")!.scrollIntoView({ block: "end" }));
    const name = screen.locator(".headed", { has: screen.getByRole("heading", { name: "Default" }) });
    // It stands right under the head of the page, with no source between them.
    await expect(name).toHaveText("Default30In All");
    const gap = () =>
      name.evaluate((el) => {
        // The bar of a narrow screen is at its lower edge, out of the head.
        const parts = [...document.querySelectorAll(".top, #bar")].map((part) => part.getBoundingClientRect());
        const head = parts.filter((part) => part.top < window.innerHeight / 2).map((part) => part.bottom);
        return el.getBoundingClientRect().top - Math.max(...head);
      });
    await expect.poll(gap, `${width} px`).toBe(0);

    // A source that takes the focus does not lie under it.
    await button(screen, "Edit Source 12").focus();
    const under = async () => {
      const [source, over] = await Promise.all([button(screen, "Edit Source 12").boundingBox(), name.boundingBox()]);
      return source!.y - (over!.y + over!.height);
    };
    await expect.poll(under, `${width} px`).toBeGreaterThanOrEqual(0);
  }
});

test("the Shorts of YouTube come into the timeline when the reader shows them", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 1);
  const channel = reader.source("Channel");
  reader.entries(channel, 2);
  reader.shorts(channel);
  await page.goto(reader.url);
  await expect(page.locator(".card .headline")).toHaveText(["News 1"]);

  await page.getByRole("link", { name: "Sources" }).click();
  await page.getByRole("link", { name: "Hidden" }).click();
  await expect(page).toHaveURL(/\/sources\/hidden$/);
  const shown = page.waitForResponse(/\/api\/shorts$/);
  await page.getByLabel("Show YouTube Shorts in the timelines").check();
  await shown;
  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(page.locator(".card .headline")).toHaveText(["News 1", "Channel 1", "Channel 2"]);
});

test("a hide rule keeps the entries with its words out of the timeline until it is removed", async ({
  page,
  reader,
}) => {
  reader.entries(reader.source("News"), 1);
  reader.entries(reader.source("Sport"), 2);
  await page.goto(`${reader.url}/sources/hidden`);
  await page.getByLabel("Words of a new hide rule").fill("SPORT");
  await button(page, "Hide").click();
  await expect(page.locator(".rules li")).toHaveText(["SPORTRemove"]);
  expect(await reader.unseen()).toEqual(["News 1"]);
  await button(page, "Remove the rule SPORT").click();
  await expect(page.locator(".rules li")).toHaveCount(0);
  expect(await reader.unseen()).toEqual(["Sport 1", "News 1", "Sport 2"]);
});

test("a source that the reader picks gets a new title and a new folder", async ({ page, reader }) => {
  reader.folder("Photo");
  reader.source("News");
  await page.goto(`${reader.url}/sources`);

  await button(page, "Edit News").click();
  await page.getByLabel("Title of the source").fill("Daily news");
  await page.keyboard.press("Enter");
  await page.getByLabel("Folder of the source").selectOption({ label: "Photo" });
  await button(page, "Done").click();
  await expect(under(page, "Photo")).toHaveText(["Daily news"]);
  await expect(under(page, "Default")).toHaveCount(0);
});

test("a press and a word that are under way outlast a change of the source", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  for (const source of [reader.source("News"), reader.source("Photo story", photo)]) reader.tag(source, "Daily");
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit News").click();
  const title = page.getByLabel("Title of the source");
  await title.fill("Daily news");
  // The button is let go after the change of the title has been answered.
  await button(page, "Done").click({ delay: 300 });
  await expect(page.locator(".picked")).toHaveCount(0);
  await expect(under(page, "Default")).toHaveText(["Daily news"]);

  await button(page, "Edit Daily news").click();
  await button(page, "Daily").click();
  await title.focus();
  await title.evaluate((field: HTMLInputElement) => field.setSelectionRange(99, 99));
  await page.keyboard.type(" of the week", { delay: 30 });
  await expect(title).toHaveValue("Daily news of the week");
  await expect(button(page, "Daily")).toHaveAttribute("aria-pressed", "false");
});

test("the focus stays on the source that the reader changes", async ({ page, reader }) => {
  reader.source("Clip");
  reader.source("News");
  await page.goto(`${reader.url}/sources`);
  const row = page.locator(".item").filter({ has: page.getByLabel("Title of the source") });
  const press = async (name: string) => {
    await button(page, name).focus();
    await page.keyboard.press("Enter");
  };
  await press("Edit News");
  await expect(row).toBeFocused();
  await press("Remove");
  await expect(page.locator(".picked")).toBeFocused();
  await press("Keep");
  await expect(row).toBeFocused();
  await page.getByLabel("Title of the source").fill("Daily news");
  await page.keyboard.press("Enter");
  await expect(page.getByLabel("Title of the source")).toBeFocused();
  await press("Done");
  await expect(page.locator(".item").filter({ hasText: "Daily news" })).toBeFocused();
});

test("a source goes only when the reader confirms it, and its unseen entries leave the timeline", async ({
  page,
  reader,
}) => {
  reader.entries(reader.source("News"), 3);
  await page.goto(`${reader.url}/sources`);

  await button(page, "Edit News").click();
  await button(page, "Remove").click();
  await expect(page.locator(".item")).toContainText("Remove News? Its unseen entries leave the timeline.");
  await button(page, "Keep").click();
  expect(await reader.unseen()).toHaveLength(3);

  await button(page, "Remove").click();
  await button(page, "Remove").click();
  await expect(page.locator(".item")).toHaveCount(0);
  expect(await reader.unseen()).toHaveLength(0);
});

test("the reader chooses among the feeds that the server finds at a site", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  const long = "Donaudampfschifffahrtselektrizitätenhauptbetriebswerkbauunterbeamtengesellschaft";
  const feeds = [
    {
      feed_url: "https://example.org/feed",
      title: `Example ${long}`,
      origin: "declared",
      kind: "articles",
      per_week: 12.4,
      last_entry_at: Math.floor(Date.now() / 1000) - 3 * 24 * 60 * 60,
      headlines: ["One", "Two", `Three ${long} ${long}`],
    },
    {
      feed_url: "https://example.org/comments/feed",
      title: "Comments on Example",
      origin: "declared",
      kind: "comments",
      per_week: 0.3,
      last_entry_at: null,
      headlines: [],
    },
  ];
  // The server of the tests asks no site, so its answers are given here.
  const asked: unknown[] = [];
  await page.route("**/api/find-feeds", (route) => {
    asked.push(route.request().postDataJSON());
    return route.fulfill({ json: feeds });
  });
  await page.route("**/api/sources", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    asked.push(route.request().postDataJSON());
    return route.fulfill({ status: 204 });
  });
  await page.setViewportSize({ width: 375, height: 667 });
  await page.goto(`${reader.url}/sources`);
  const address = page.getByPlaceholder("Site or YouTube channel address");
  await address.fill("example.org");
  await page.getByLabel("Folder of the new source").selectOption({ label: "Photo" });
  await button(page, "Find feeds").click();

  const found = page.locator(".found .item");
  await expect(found).toHaveCount(2);
  await expect(found.first().locator("strong")).toHaveText(`Example ${long}`);
  await expect(found.first().locator(".address").first()).toHaveText(
    /^declared by the site · articles · about 12 a week · last entry: \d.+$/,
  );
  await expect(found.first().locator(".latest")).toHaveText(["One", "Two", `Three ${long} ${long}`]);
  await expect(found.nth(1).locator(".address").first()).toHaveText("declared by the site · comments · under 1 a week");
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);

  // A feed goes into the folder that is chosen, and the others stay to choose from.
  await found.first().getByRole("button", { name: "Add" }).click();
  await expect(found.first()).toContainText("Added");
  await expect(found.getByRole("button", { name: "Add" })).toHaveCount(1);
  expect(asked).toEqual([{ address: "example.org" }, { feed_url: "https://example.org/feed", folder_id: photo }]);
  await button(page, "Done").click();
  await expect(found).toHaveCount(0);
  await expect(address).toHaveValue("");

  // With the last feed of a site added, the list closes by itself.
  feeds.pop();
  await address.fill("example.org");
  await button(page, "Find feeds").click();
  await found.getByRole("button", { name: "Add" }).click();
  await expect(found).toHaveCount(0);
  await expect(address).toHaveValue("");
  await expect(page.locator(".found")).toHaveText(`Example ${long} added to Photo`);
  await address.fill("example.org");

  // The address that the reader types while the last feed is being added stays.
  await button(page, "Find feeds").click();
  await address.fill("example.net");
  await found.getByRole("button", { name: "Add" }).click();
  await expect(found).toHaveCount(0);
  await expect(address).toHaveValue("example.net");

  // An address without a feed stays, for the reader to mend it.
  feeds.pop();
  await address.fill("example.org/nothing");
  await button(page, "Find feeds").click();
  await expect(page.locator(".note")).toContainText([
    "No feed found at this address. If the site links one as RSS or Atom, give the address of that link.",
  ]);
  await expect(address).toHaveValue("example.org/nothing");
});

test("the sources leave as an OPML file and come in from one", async ({ page, reader }) => {
  reader.source("News");
  reader.source("Photo story", reader.folder("Photo"));
  await page.goto(`${reader.url}/sources`);

  const downloaded = page.waitForEvent("download");
  await page.getByRole("link", { name: "Export", exact: true }).click();
  const download = await downloaded;
  expect(download.suggestedFilename()).toBe("rundschau.opml");
  const kept = readFileSync(await download.path(), "utf8");
  expect(kept).toContain('<outline type="rss" text="News" title="News" xmlUrl="https://example.org/News"/>');
  expect(kept).toContain('<outline text="Photo" title="Photo">');

  // A file of another program brings its folders. The feeds are on this
  // machine, so the server of the test asks none of them.
  const file = `<?xml version="1.0"?>
    <opml version="1.0"><body>
      <outline text="News" xmlUrl="https://example.org/News"/>
      <outline text="Music">
        <outline text="Song" xmlUrl="http://127.0.0.1:9/song"/>
        <outline text="Hymn" xmlUrl="http://127.0.0.1:9/hymn"/>
        <outline text="Old style" xmlUrl="feed://127.0.0.1:9/old"/>
      </outline>
    </body></opml>`;
  /** Gives the import a file, as the reader does in the dialog. */
  const choose = async (name: string, text: string) => {
    const chooser = page.waitForEvent("filechooser");
    await button(page, "Import").click();
    await (await chooser).setFiles({ name, mimeType: "text/plain", buffer: Buffer.from(text) });
  };
  await choose("feeds.opml", file);
  await expect(page.locator(".told")).toHaveText(
    "2 sources added, 1 already here. Left out, without an http or https address: feed://127.0.0.1:9/old.",
  );
  await expect(under(page, "Music")).toHaveText(["Hymn", "Song"]);
  await expect(page.locator("#folders nav a")).toHaveText(["All", "Default", "Photo", "Music"]);

  await choose("page.html", "<html></html>");
  await expect(page.locator(".note", { hasText: "Failed: the file is not OPML" })).toBeInViewport();
  await expect(page.locator(".told")).toHaveText("");
});

test("an address that is refused stays in its field", async ({ page, reader }) => {
  await page.goto(`${reader.url}/sources`);
  const address = page.getByPlaceholder("Site or YouTube channel address");
  // The server asks only public addresses, and this one is the reader's own.
  await address.fill(`${reader.url}/feed`);
  await button(page, "Find feeds").click();
  await expect(page.locator(".note", { hasText: "Failed: " })).toBeVisible();
  await expect(address).toHaveValue(`${reader.url}/feed`);
  await expect(button(page, "Find feeds")).toBeEnabled();
});

test("a change that does not reach the server says so beside it", async ({ page, reader }) => {
  reader.source("News");
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit News").click();

  await page.route("**/api/sources/*", (route) => route.abort());
  await page.getByLabel("Title of the source").fill("Daily news");
  await page.keyboard.press("Enter");
  const picked = page.locator(".picked");
  await expect(picked.locator(".note")).toHaveText("Failed: the server does not answer");
  await expect(page.getByLabel("Title of the source")).toHaveValue("News");
  await picked.getByRole("button", { name: "Remove" }).click();
  await picked.getByRole("button", { name: "Remove" }).click();
  await expect(picked.locator(".note")).toHaveText("Failed: the server does not answer");
});

test("a change that fails when its row has closed opens the row again", async ({ page, reader }) => {
  reader.source("News");
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit News").click();
  await page.route("**/api/sources/*", (route) => route.abort());
  await page.getByLabel("Title of the source").fill("Daily news");
  await button(page, "Done").click();
  await expect(page.locator(".picked .note")).toHaveText("Failed: the server does not answer");
  await expect(page.getByLabel("Title of the source")).toHaveValue("News");
});

test("the box of a folder that fails to change says so under the folder", async ({ page, reader }) => {
  await page.setViewportSize({ width: 375, height: 667 });
  for (const name of ["Art", "Music", "Photo", "Science", "Travel"])
    reader.source(`${name} story`, reader.folder(name));
  await page.goto(`${reader.url}/sources`);
  await page.route("**/api/folders/*/common", (route) => route.abort());
  await page.getByLabel("Show Travel in All").click();
  const travel = page.locator("section", { hasText: "Travel story" });
  await expect(travel.locator(".note")).toHaveText("Failed: the server does not answer");
  await expect(travel.locator(".note")).toBeInViewport();
  await expect(page.getByLabel("Show Travel in All")).toBeChecked();
});

test("a source that has failed for more than a day says so", async ({ page, reader }) => {
  reader.failing(reader.source("Gone"), 25, "HTTP 404");
  reader.failing(reader.source("Slow"), 1, "timed out");
  await page.goto(`${reader.url}/sources`);
  await expect(page.locator(".item")).toHaveCount(2);
  await expect(page.locator(".failing")).toHaveCount(1);
  await expect(page.locator(".item").filter({ hasText: "Gone" }).locator(".failing")).toContainText("HTTP 404");
});

test("the list of sources shows the last change when an older answer comes after it", async ({ page, reader }) => {
  reader.folder("Photo");
  reader.source("News");
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit News").click();

  // The list that the first change asks for is told before the second change and comes after it.
  let asked = 0;
  let told = () => {};
  const old = new Promise<void>((done) => (told = done));
  let release = () => {};
  const held = new Promise<void>((done) => (release = done));
  await page.route("**/api/sources", async (route) => {
    const first = ++asked === 1;
    const response = await route.fetch();
    if (first) {
      told();
      await held;
    }
    await route.fulfill({ response });
  });
  await page.getByLabel("Title of the source").fill("Daily news");
  await page.keyboard.press("Enter");
  await old;
  await page.getByLabel("Folder of the source").selectOption({ label: "Photo" });
  await button(page, "Done").click();
  await expect(under(page, "Photo")).toHaveText(["Daily news"]);
  const late = page.waitForResponse("**/api/sources");
  release();
  await late;
  await page.evaluate(() => new Promise((done) => setTimeout(done, 100)));
  await expect(under(page, "Photo")).toHaveText(["Daily news"]);
});

test("a change of the folders leaves the list of sources as the reader has it", async ({ page, reader }) => {
  reader.source("News");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${reader.url}/sources`);
  await page.getByPlaceholder("Site or YouTube channel address").fill("https://example.org/half-typed");

  await page.getByRole("button", { name: "menu" }).click();
  await button(page, "Edit folders").click();
  await page.getByPlaceholder("New folder").fill("Photo");
  await page.keyboard.press("Enter");
  // The menu stays open, and the field takes the next folder.
  await expect(button(page, "Photo")).toBeVisible();
  await expect(page.getByPlaceholder("New folder")).toBeFocused();

  await page.keyboard.press("Escape");
  await expect(page.getByRole("heading", { name: "Photo" })).toBeVisible();
  await expect(page.getByPlaceholder("Site or YouTube channel address")).toHaveValue("https://example.org/half-typed");
});

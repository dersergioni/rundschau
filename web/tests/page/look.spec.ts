import { expect, giveLook, test } from "./reader.js";

/** Width and height of an iPhone, an iPad and a Mac, upright and on the side. */
const SCREENS = [
  [375, 667],
  [393, 852],
  [430, 932],
  [667, 375],
  [852, 393],
  [932, 430],
  [744, 1133],
  [820, 1180],
  [1133, 744],
  [1180, 820],
  [1440, 900],
];

test("a wide screen has the folders at the side, a narrow one behind the menu", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  reader.entries(reader.source("Photo story", photo), 3);
  await page.setViewportSize({ width: 1024, height: 768 });
  await page.goto(reader.url);
  const folder = page.getByRole("link", { name: /^Photo(,|$)/ });
  const menu = page.getByRole("button", { name: "menu" });
  await expect(folder).toBeVisible();
  await expect(menu).toBeHidden();

  await page.setViewportSize({ width: 390, height: 844 });
  await expect(folder).toBeHidden();
  // The head names the view.
  const here = page.locator("#here");
  await expect(here).toHaveText("All");
  await menu.click();
  await folder.click();
  await expect(page).toHaveURL(`${reader.url}/folder/${photo}`);
  await expect(folder).toBeHidden();
  await expect(here).toHaveText("Photo");
  await expect(page.locator(".card")).toHaveCount(3);
});

test("on a phone a long folder name takes more lines, and its number stays at the edge", async ({ reader }) => {
  const long = "Photography, exhibitions and everything about old cameras";
  reader.entries(reader.source("Pictures", reader.folder(long)), 30);
  reader.entries(reader.source("Songs", reader.folder("Music")), 5);
  const phone = await reader.device({ viewport: { width: 393, height: 690 }, hasTouch: true });
  await phone.goto(reader.url);
  await expect(phone.locator("#here")).toHaveText("All");
  await phone.getByRole("button", { name: "menu" }).tap();
  const link = (name: string) => phone.locator("#menu a").filter({ hasText: name });
  await expect(link(long).locator(".count")).toHaveText("30");
  const [tall, short] = [(await link(long).boundingBox())!, (await link("Music").boundingBox())!];
  expect(tall.height).toBeGreaterThan(short.height);
  expect(short.y).toBeGreaterThanOrEqual(tall.y + tall.height);
  const edge = (name: string) =>
    link(name)
      .locator(".count")
      .evaluate((count) => count.getBoundingClientRect().right);
  expect(await edge(long)).toBeCloseTo(await edge("Music"));
  // The pages stand one under another, as the folders do.
  const [bookmarks, sources, account] = await Promise.all(
    ["Bookmarks", "Sources", "Account"].map((n) => link(n).boundingBox()),
  );
  expect(sources!.y).toBeGreaterThanOrEqual(bookmarks!.y + bookmarks!.height);
  expect(account!.y).toBeGreaterThanOrEqual(sources!.y + sources!.height);
  expect(account!.x).toBe(bookmarks!.x);
});

test("the reader narrows the side panel to its signs and widens it again, and the row above stays as it is", async ({
  page,
  reader,
}) => {
  const photo = reader.folder("Photo");
  reader.entries(reader.source("Photo story", photo), 3);
  const folder = page.getByRole("link", { name: /^Photo(,|$)/ });
  const menu = page.getByRole("button", { name: "menu" });
  const panel = page.getByRole("button", { name: "Side panel" });
  const left = async () => (await page.locator(".card").first().boundingBox())!.x;
  // The name, the button and the title of the view. The tools end where the cards end.
  const row = () => Promise.all([".brand", "#panel-button", "#title"].map((part) => page.locator(part).boundingBox()));
  // The line under the head reaches the right edge of the screen, and the line under the name meets it.
  const line = () =>
    page.evaluate(() => {
      const [top, bar] = [".top", "#bar"].map((part) => document.querySelector(part)!.getBoundingClientRect());
      return [bar.right === document.documentElement.clientWidth, top.bottom === bar.bottom];
    });

  // The low window has no room for the whole side panel.
  for (const [width, height] of [
    [1280, 800],
    [820, 300],
  ]) {
    await page.setViewportSize({ width, height });
    await page.goto(reader.url);
    await expect(panel).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".card")).toHaveCount(3);
    const [beside, shown] = [await left(), await row()];
    expect(await line()).toEqual([true, true]);

    await panel.click();
    await expect(panel).toHaveAttribute("aria-pressed", "false");
    await expect(folder).toBeHidden();
    await expect(menu).toBeHidden();
    await expect(page.getByRole("link", { name: "Bookmarks" })).toBeInViewport();
    expect(await left()).toBeLessThan(beside);
    expect(await row()).toEqual(shown);
    expect(await line()).toEqual([true, true]);

    // The choice is kept.
    await page.reload();
    await expect(page.locator("#title")).toHaveText("All");
    await expect(folder).toBeHidden();

    await panel.click();
    await expect(folder).toBeVisible();
    expect(await row()).toEqual(shown);
  }

  // A narrow screen has no panel to narrow.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(panel).toBeHidden();
  await expect(menu).toBeVisible();
});

test("the heads of the side panel and of the view meet in one line on every view", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 5, 2);
  // A Mac, and an iPad, whose buttons are larger for a finger.
  const ipad = await reader.device({ viewport: { width: 1180, height: 820 }, hasTouch: true });
  await page.setViewportSize({ width: 1180, height: 820 });
  for (const [screen, coarse] of [
    [page, false],
    [ipad, true],
  ] as const) {
    expect(await screen.evaluate(() => matchMedia("(pointer: coarse)").matches)).toBe(coarse);
    for (const hidden of [false, true]) {
      for (const [path, title] of [
        ["/", "All"],
        ["/sources", "Sources"],
        ["/bookmarks", "Bookmarks"],
        ["/account", "Account"],
      ]) {
        await screen.goto(reader.url + path);
        await expect(screen.locator("#title")).toHaveText(title);
        const panel = screen.getByRole("button", { name: "Side panel" });
        // The button is pressed while the panel is shown.
        if ((await panel.getAttribute("aria-pressed")) === String(hidden)) await panel.click();
        const where = `${path}, coarse: ${coarse}, panel hidden: ${hidden}`;
        const bottom = (selector: string) =>
          screen.locator(selector).evaluate((el) => el.getBoundingClientRect().bottom);
        expect(await bottom(".top"), where).toBe(await bottom("#bar"));
        // Under a hidden panel the line is the bar's alone.
        const line = await screen.locator(".top").evaluate((el) => getComputedStyle(el).borderBottomColor);
        expect(line === "rgba(0, 0, 0, 0)", where).toBe(hidden);
      }
    }
  }
});

test("a long title gives way to the tools of the view, and the heads still meet", async ({ reader }) => {
  const folder = reader.folder("Technology and everything around it");
  const source = reader.source("News", folder);
  reader.tag(source, "YouTube");
  reader.entries(source, 60, 30);
  const mini = await reader.device({ viewport: { width: 744, height: 1133 }, hasTouch: true });
  await mini.goto(`${reader.url}/folder/${folder}?tag=YouTube`);
  await expect(mini.locator("#title")).toHaveText("Technology and everything around it · YouTube");
  await expect(mini.getByRole("button", { name: "Skip to newest" })).toBeVisible();
  const bottom = (selector: string) => mini.locator(selector).evaluate((el) => el.getBoundingClientRect().bottom);
  expect(await bottom(".top")).toBe(await bottom("#bar"));
  expect(await mini.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);
});

test("a button begins where the text above it begins, and buttons side by side stand apart", async ({
  page,
  reader,
}) => {
  await reader.invite();
  // The buttons of the page, not of the bar above it.
  const button = (name: string) => page.locator("#main").getByRole("button", { name, exact: true });
  const left = async (name: string) => (await button(name).boundingBox())!.x;
  const right = async (name: string) => {
    const box = (await button(name).boundingBox())!;
    return box.x + box.width;
  };

  await page.goto(`${reader.url}/account`);
  const edge = (await page.getByRole("heading", { name: "Devices" }).boundingBox())!.x;
  expect(await left("Rename")).toBe(edge);
  expect(await left("Sign out")).toBe((await right("Rename")) + 24);
  expect(await left("New invitation")).toBe(edge);
  expect(await left("Remove")).toBe((await right("New invitation")) + 24);

  await page.goto(`${reader.url}/sources`);
  const out = (await page.getByRole("link", { name: "Export" }).boundingBox())!;
  expect(await left("Import")).toBe(out.x + out.width + 24);
});

test("the side panel ends with the version and the commit that the server is built from", async ({ page, reader }) => {
  await page.goto(reader.url);
  const build = page.locator("#menu .build");
  await expect(build).toHaveText(/^Version \d+\.\d+\.\d+(-beta\.\d+)? · [0-9a-f]{7}\+?$/);
  await expect(build.getByRole("link")).toHaveAttribute(
    "href",
    /^https:\/\/github\.com\/dersergioni\/rundschau\/commit\/[0-9a-f]{40}$/,
  );
});

test("the theme is that of the device until the reader chooses one", async ({ page, reader }) => {
  const [light, dark] = ["rgb(243, 244, 245)", "rgb(21, 23, 26)"];
  const paper = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto(reader.url);
  const theme = page.getByRole("button", { name: "Theme" });
  await expect(theme).toHaveAccessibleName("Theme: auto");
  await expect(theme.locator(".auto")).toBeVisible();
  expect(await paper()).toBe(dark);

  await theme.click();
  await expect(theme).toHaveAccessibleName("Theme: light");
  await expect(theme.locator(".light")).toBeVisible();
  await expect(theme.locator(".auto")).toBeHidden();
  await expect(theme.locator(".dark")).toBeHidden();
  expect(await paper()).toBe(light);
  await page.reload();
  await expect(theme).toHaveAccessibleName("Theme: light");
  expect(await paper()).toBe(light);

  await page.emulateMedia({ colorScheme: "light" });
  await theme.click();
  await expect(theme).toHaveAccessibleName("Theme: dark");
  expect(await paper()).toBe(dark);
  await theme.click();
  await expect(theme).toHaveAccessibleName("Theme: auto");
  expect(await paper()).toBe(light);
});

test("nothing reaches beyond the screen", async ({ page, reader }) => {
  const long = "Donaudampfschifffahrtselektrizitätenhauptbetriebswerkbauunterbeamtengesellschaft and what came of it";
  const source = reader.source(long, reader.folder("A folder with quite a long name"));
  reader.tag(source, "Long reads about programming languages and tools");
  reader.entries(source, 30, 10);
  reader.pictures(source);
  await page.goto(reader.url);
  for (const look of ["compact", "small", "pictures"]) {
    await page.evaluate((all) => localStorage.setItem("looks", JSON.stringify({ all, own: {} })), look);
    for (const [width, height] of SCREENS) {
      await page.setViewportSize({ width, height });
      for (const path of ["/", "/sources", "/account"]) {
        await page.goto(reader.url + path);
        await expect(page.locator(".card, .item").first()).toBeVisible();
        const beyond = () => page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
        expect(await beyond(), `${path} at ${width}x${height}, ${look}`).toBeLessThanOrEqual(0);
        if (path === "/account" && look === "compact") {
          await page.getByRole("button", { name: "Invite a reader" }).click();
          await expect(page.getByLabel("Link")).toBeVisible();
          expect(await beyond(), `a link at ${width}x${height}`).toBeLessThanOrEqual(0);
        }
        if (path !== "/sources") continue;
        // The source that is picked, and the question before it goes.
        await page.locator(".named button").click();
        expect(await beyond(), `a picked source at ${width}x${height}`).toBeLessThanOrEqual(0);
        await page.getByRole("button", { name: "Remove" }).click();
        expect(await beyond(), `a source to remove at ${width}x${height}`).toBeLessThanOrEqual(0);
      }
    }
  }
});

test("a list with pictures has a small one at the end of each row, and a row without one is all text", async ({
  page,
  reader,
}) => {
  const story = reader.source("Photo story");
  reader.entries(story, 3);
  reader.pictures(story);
  reader.entries(reader.source("News"), 1);
  // The picture of the first entry turns out not to be there.
  await page.route("**/api/entries/1/picture", (route) => route.fulfill({ status: 404 }));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(reader.url);
  await expect(page.locator(".card")).toHaveCount(4);
  await giveLook(page, "list with pictures");
  await expect(page.locator(".media")).toHaveCount(2);
  const row = (headline: string) => page.locator(".card").filter({ hasText: headline });
  const box = async (headline: string, part: string) => (await row(headline).locator(part).boundingBox())!;
  const [picture, text] = [await box("Photo story 2", ".media"), await box("Photo story 2", ".headline")];
  expect([picture.width, picture.height, picture.x + picture.width]).toEqual([112, 84, 374]);
  expect(text.x + text.width).toBe(picture.x - 12);
  for (const bare of ["Photo story 1", "News 1"]) expect((await box(bare, ".headline")).width).toBe(358);
  await expect(row("Photo story 3").locator(".media a")).toHaveAttribute("href", "https://example.org/3");
});

test("a row of the list with pictures has two lines of the description, and none on a phone", async ({
  page,
  reader,
}) => {
  const story = reader.source("Photo story");
  reader.entries(story, 1);
  reader.pictures(story);
  reader.described(story, ", with more words than two lines of a row have room for".repeat(9));
  const news = reader.source("News");
  reader.entries(news, 1);
  reader.described(news);
  reader.entries(reader.source("Talk"), 1);
  await page.goto(reader.url);
  await giveLook(page, "list with pictures");
  const about = page.locator(".about");
  await expect(about).toHaveCount(2);
  const row = (headline: string) => page.locator(".card").filter({ hasText: headline });
  const box = async (headline: string, part: string) => (await row(headline).locator(part).boundingBox())!;
  for (const [width, height] of SCREENS) {
    await page.setViewportSize({ width, height });
    const name = `${width}x${height}`;
    await expect(about.filter({ visible: true }), name).toHaveCount(width < 730 ? 0 : 2);
    if (width < 730) continue;
    const [long, short] = [await box("Photo story 1", ".about"), await box("News 1", ".about")];
    expect([long.height, short.height], name).toEqual([42, 22]);
    expect(long.x + long.width, name).toBeLessThanOrEqual((await box("Photo story 1", ".media")).x - 12);
    expect((await box("News 1", ".meta")).y, name).toBeGreaterThanOrEqual(short.y + short.height);
  }
});

test("a timeline shows tiles with pictures when the reader chooses so", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  const story = reader.source("Photo story", photo);
  reader.entries(story, 3);
  reader.pictures(story);
  const news = reader.source("News");
  reader.entries(news, 2);
  reader.described(news);
  await page.goto(`${reader.url}/folder/${photo}`);
  const look = page.getByRole("button", { name: /^Look: / });
  const forAll = page.getByRole("button", { name: "For all" });
  const drawn = () =>
    page.locator(".picture").evaluateAll((all) => all.filter((p) => (p as HTMLImageElement).naturalWidth > 0).length);
  await expect(page.locator(".card")).toHaveCount(3);
  await expect(look).toHaveAccessibleName("Look: list");
  await expect(page.locator(".picture")).toHaveCount(0);
  await expect(forAll).toBeHidden();

  // The tiles stand side by side.
  await giveLook(page, "tiles");
  await expect(page.locator(".card.pictures")).toHaveCount(3);
  await expect.poll(drawn).toBe(3);
  const tops = await page.locator(".card").evaluateAll((all) => all.map((card) => card.getBoundingClientRect().top));
  expect(new Set(tops).size).toBe(1);

  // The look belongs to the folder, and it is kept.
  await page.reload();
  await expect(page.locator(".picture")).toHaveCount(3);
  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(page.locator(".card")).toHaveCount(5);
  await expect(page.locator(".picture")).toHaveCount(0);
  await expect(look).toHaveAccessibleName("Look: list");

  // "For all" is offered after a change of the look, and gives that look to every list.
  await expect(forAll).toBeHidden();
  await giveLook(page, "tiles");
  await expect(page.locator(".card.pictures")).toHaveCount(5);
  await forAll.click();
  await expect(forAll).toBeHidden();
  await page.getByRole("link", { name: /^Photo(,|$)/ }).click();
  await expect(page.locator(".picture")).toHaveCount(3);
  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(page.locator(".card.pictures")).toHaveCount(5);
  await expect(page.locator(".picture")).toHaveCount(3);
  await expect(forAll).toBeHidden();

  // An entry without a picture has its description in the place of one, and the place is the same.
  await expect(page.locator(".about")).toHaveText(["About News 1", "About News 2"]);
  const places = await page
    .locator(".media")
    .evaluateAll((all) => all.map((place) => `${place.clientWidth}x${place.clientHeight}`));
  expect(new Set(places).size).toBe(1);

  // Another device has looks of its own.
  const other = await reader.device();
  await other.goto(`${reader.url}/folder/${photo}`);
  await expect(other.locator(".card")).toHaveCount(3);
  await expect(other.locator(".card.pictures")).toHaveCount(0);
});

test("the menu scrolls behind the row of its button", async ({ page, reader }) => {
  for (let i = 0; i < 20; i++) reader.folder(`Folder ${i}`);
  await page.setViewportSize({ width: 390, height: 600 });
  await page.goto(reader.url);
  await expect(page.locator("#here")).toHaveText("All");
  const button = page.getByRole("button", { name: "menu" });
  await button.click();
  const row = (await page.locator("#menu .last").boundingBox())!;
  expect([row.x, row.width, row.y + row.height]).toEqual([0, 390, 600]);
  const sign = (await button.boundingBox())!;
  expect(sign.y - row.y).toBe(9);

  // The last link comes to stand above the row.
  const account = page.getByRole("link", { name: "Account" });
  await account.focus();
  const link = (await account.boundingBox())!;
  expect(link.y + link.height).toBeLessThanOrEqual(row.y);
  await account.click();
  await expect(page).toHaveURL(/account$/);
});

test("the page under the open menu does not scroll", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 90, 30);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(reader.url);
  await expect(page.locator(".card").first()).toBeAttached();
  const menu = page.getByRole("button", { name: "menu" });
  const scrolled = () => page.evaluate(() => window.scrollY);
  const before = await scrolled();

  await menu.click();
  await page.mouse.move(200, 600);
  await page.mouse.wheel(0, 600);
  await page.evaluate(() => new Promise((done) => setTimeout(done, 300)));
  expect(await scrolled()).toBe(before);
  expect(await reader.unseen()).toHaveLength(60);
  await page.keyboard.press("Escape");
  await expect(menu).toHaveAttribute("aria-expanded", "false");
  await expect(menu).toBeFocused();
});

test("what a feed says is shown as text", async ({ page, reader }) => {
  const markup = '<img src=x onerror="window.broken = 1">';
  const source = reader.source(markup, reader.folder(markup));
  reader.entries(source, 3);
  reader.pictures(source);
  await page.goto(reader.url);
  await page.evaluate(() => localStorage.setItem("looks", JSON.stringify({ all: "pictures", own: {} })));
  for (const path of ["/", "/sources"]) {
    await page.goto(reader.url + path);
    await expect(page.getByText(markup).first()).toBeVisible();
  }
  await page.locator(".named button").click();
  await page.getByRole("button", { name: "Remove" }).click();
  await expect(page.getByText(`Remove ${markup}?`)).toBeVisible();
  expect(await page.evaluate(() => (window as { broken?: number }).broken)).toBeUndefined();
});

test("where the screen has room, the bar and the cards stay put when the look changes and the panel goes", async ({
  page,
  reader,
}) => {
  reader.entries(reader.source("News"), 20, 10);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(reader.url);
  await expect(page.locator(".card")).toHaveCount(20);
  const places = () =>
    page.evaluate(() =>
      ["#title", "#search", "#tools", "#looks", ".for-all", ".card"].map((part) => {
        const box = document.querySelector(part)!.getBoundingClientRect();
        return [part, box.left, box.right];
      }),
    );
  const before = await places();
  const panel = page.getByRole("button", { name: "Side panel" });

  // The bar keeps its places in every look, with "For all" offered or not.
  for (const look of ["list with pictures", "tiles"] as const) {
    await giveLook(page, look);
    await expect(page.locator(".for-all")).toBeVisible();
    expect((await places()).slice(0, 5)).toEqual(before.slice(0, 5));
  }
  await giveLook(page, "list");
  expect(await places()).toEqual(before);

  // The cards stand in the middle, and with the panel gone they are still there.
  await panel.click();
  await expect(panel).toHaveAttribute("aria-pressed", "false");
  expect(await places()).toEqual(before);
  const card = before[5];
  expect(card[1] as number).toBeCloseTo(1440 - (card[2] as number), 0);
});

test("the place in the timeline stays when the side panel goes and comes, in rows and in tiles", async ({
  page,
  reader,
}) => {
  reader.entries(reader.source("News"), 200, 120);
  const panel = page.getByRole("button", { name: "Side panel" });
  // The page takes in a change at the next frame, before the screen shows it.
  const settled = () =>
    page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  // The number of the entry at the top edge.
  const top = () =>
    page.evaluate(() => {
      const edge = document.getElementById("bar")!.getBoundingClientRect().bottom;
      const card = [...document.querySelectorAll(".card")].find((c) => c.getBoundingClientRect().bottom > edge)!;
      return Number(card.querySelector(".headline")!.textContent!.split(" ")[1]);
    });
  // Where the panel leaves the tiles as many in a line, and where it does not.
  for (const width of [1440, 1180])
    for (const look of ["list", "tiles"] as const) {
      await page.setViewportSize({ width, height: 800 });
      await page.goto(reader.url);
      await expect(page.locator(".card").first()).toBeVisible();
      await giveLook(page, look);
      // At once, as a wheel scrolls smoothly in some browsers.
      await page.evaluate(() => window.scrollBy(0, 900));
      await settled();
      const at = await top();
      const where = `${width} px, ${look}`;
      expect(at, where).toBeGreaterThan(121);

      // A line of tiles of another length begins a few entries earlier.
      for (const pressed of ["false", "true"]) {
        await panel.click();
        await expect(panel).toHaveAttribute("aria-pressed", pressed);
        await settled();
        expect(at - (await top()), where).toBeGreaterThanOrEqual(0);
        expect(at - (await top()), where).toBeLessThan(4);
      }
    }
});

test("the narrow side panel lays the folders over the page until one is chosen, Escape or a press beside them", async ({
  page,
  reader,
}) => {
  reader.entries(reader.source("Photo story", reader.folder("Photo")), 3);
  const folder = page.getByRole("link", { name: /^Photo(,|$)/ });
  const folders = page.getByRole("button", { name: "Folders and tags" });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(reader.url);
  await expect(folder).toBeVisible();
  await page.getByRole("button", { name: "Side panel" }).click();
  await expect(folder).toBeHidden();

  await folders.click();
  await expect(folder).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(folder).toBeHidden();
  await expect(folders).toBeFocused();

  // From the keyboard the focus goes on to the first of the folders.
  await page.keyboard.press("Enter");
  await expect(page.locator("#folders").getByRole("link", { name: "All" })).toBeFocused();
  await page.mouse.click(1000, 400);
  await expect(folder).toBeHidden();

  await folders.click();
  await folder.click();
  await expect(page.locator("#title")).toHaveText("Photo");
  await expect(folder).toBeHidden();
  await expect(page.locator(".card")).toHaveCount(3);
});

import type { Page } from "@playwright/test";
import { Reader, expect, giveLook, test } from "./reader.js";

/** A source "News" with 30 seen and 60 unseen entries. */
function news(reader: Reader): void {
  reader.entries(reader.source("News"), 90, 30);
}

const card = (page: Page, headline: string) => page.locator(".card").filter({ hasText: new RegExp(`^${headline}\\D`) });

/** How far the top of the card is below the bar, in pixels. */
async function belowBar(page: Page, headline: string): Promise<number> {
  const top = (await card(page, headline).boundingBox())!.y;
  const bar = (await page.locator("#bar").boundingBox())!;
  return top - (bar.y + bar.height);
}

/** How far down the reading area under the bar the line stands, as a share of it. */
const lineAt = (page: Page) =>
  page.evaluate(() => {
    const top = document.getElementById("bar")!.getBoundingClientRect().bottom;
    return (document.querySelector(".mark")!.getBoundingClientRect().top - top) / (innerHeight - top);
  });

/**
 * Turns the wheel with the pointer over the cards, as a reader does, until
 * `distance` is gone. The wheel does not wait for the scrolling, which some
 * browsers do smoothly.
 */
async function wheelBy(page: Page, distance: () => Promise<number>): Promise<void> {
  const cards = (await page.locator("#main").boundingBox())!;
  await page.mouse.move(cards.x + cards.width / 2, 400);
  await expect(async () => {
    await page.mouse.wheel(0, await distance());
    await expect.poll(async () => Math.abs(await distance()), { timeout: 1000 }).toBeLessThan(1);
  }).toPass();
}

/** Scrolls until the card stands at the top edge. */
const scrollTo = (page: Page, headline: string) => wheelBy(page, () => belowBar(page, headline));

test("the timeline opens where the reader stopped", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(page.locator(".card.seen")).toHaveCount(30);
  await expect(page.locator(".card:not(.seen)")).toHaveCount(60);

  // The line marks the border a sixth of the way down, under the end of the last seen entries.
  expect(await lineAt(page)).toBeCloseTo(1 / 6, 2);
  await expect(page.locator(".mark + .card .headline")).toHaveText("News 31");
  await expect(card(page, "News 30")).toBeInViewport({ ratio: 0.1 });
  await expect(card(page, "News 31")).toBeInViewport();
});

test("a card that scrolls past the top edge is seen, here and on the server", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();

  await scrollTo(page, "News 41");
  await expect(card(page, "News 40")).toHaveClass(/seen/);
  await expect(card(page, "News 41")).not.toHaveClass(/seen/);
  await expect.poll(async () => (await reader.unseen())[0]).toBe("News 41");

  await page.reload();
  await expect(page.locator(".mark + .card .headline")).toHaveText("News 41");
  expect(await lineAt(page)).toBeCloseTo(1 / 6, 2);
});

test("the card at the top edge stays there when the side panel goes and comes", async ({ page, reader }) => {
  const title = "A source with a headline long enough to take two lines beside the side panel";
  reader.entries(reader.source(title), 90, 30);
  await page.setViewportSize({ width: 1000, height: 700 });
  await page.goto(reader.url);
  const at = `${title} 41`;
  await expect(card(page, at)).toBeAttached();
  await scrollTo(page, at);
  const panel = page.getByRole("button", { name: "Side panel" });

  const height = async () => (await card(page, at).boundingBox())!.height;
  const beside = await height();
  // The page puts the card back before the screen is drawn again.
  const drawn = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => setTimeout(done))));
  await panel.click();
  await drawn();
  expect(await height()).toBeLessThan(beside);
  expect(Math.abs(await belowBar(page, at))).toBeLessThan(2);
  await panel.click();
  await drawn();
  expect(await height()).toBe(beside);
  expect(Math.abs(await belowBar(page, at))).toBeLessThan(2);
});

test("to newest marks everything, and undo takes it back", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  const newest = page.getByRole("button", { name: "Skip to newest" });
  await newest.click();
  await expect(page.locator(".end")).toBeInViewport();
  await expect(page.locator(".card:not(.seen)")).toHaveCount(0);
  expect(await reader.unseen()).toEqual([]);
  // Nothing is left to skip.
  await expect(newest).toBeHidden();

  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.locator(".card:not(.seen)")).toHaveCount(60);
  await expect(page.getByRole("button", { name: "Undo" })).toBeHidden();
  await expect(newest).toBeVisible();
  expect((await reader.unseen())[0]).toBe("News 31");
});

test("read from here returns to an entry that was seen", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(page.getByRole("button", { name: "Read from here" })).toBeHidden();

  await scrollTo(page, "News 20");
  await page.getByRole("button", { name: "Read from here" }).click();
  await expect(page.locator(".mark + .card .headline")).toHaveText("News 20");
  expect((await reader.unseen())[0]).toBe("News 20");
});

for (const width of [375, 412, 500])
  test(`the bar of a phone ${width} px wide is one line, whatever buttons it has`, async ({ page, reader }) => {
    news(reader);
    await page.setViewportSize({ width, height: 667 });
    await page.goto(reader.url);
    const height = async () => (await page.locator("#bar").boundingBox())!.height;
    const one = await height();
    const undo = page.getByRole("button", { name: "Undo" });
    const from = page.getByRole("button", { name: "Read from here" });
    const newest = page.getByRole("button", { name: "Skip to newest" });
    await expect(newest).toBeVisible();

    // "Skip to newest" stays beside the others where it has room.
    await scrollTo(page, "News 20");
    await expect(from).toBeVisible();
    await expect(newest).toBeVisible({ visible: width >= 412 });
    expect(await height()).toBe(one);
    await giveLook(page, "tiles");
    await expect(page.getByRole("button", { name: "For all" })).toBeVisible();
    await expect(newest).toBeVisible({ visible: width >= 500 });
    expect(await height()).toBe(one);
    await from.click();
    await expect(from).toBeHidden();
    await expect(newest).toBeVisible();
    expect(await height()).toBe(one);

    await newest.click();
    await expect(undo).toBeVisible();
    expect(await height()).toBe(one);
    await scrollTo(page, "News 50");
    await expect(from).toBeVisible();
    await expect(undo).toBeHidden();
    expect(await height()).toBe(one);
  });

test("a dot parts the two buttons of the bar while both are there", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  const dot = () => page.evaluate(() => getComputedStyle(document.querySelector(".back")!, "::after").content);
  await expect(page.getByRole("button", { name: "Skip to newest" })).toBeVisible();
  expect(await dot()).toBe("none");

  await scrollTo(page, "News 20");
  await expect(page.getByRole("button", { name: "Read from here" })).toBeVisible();
  expect(await dot()).toBe('"·"');
});

test("the focus of a button that goes moves on to the reading position", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await scrollTo(page, "News 20");
  await page.getByRole("button", { name: "Read from here" }).focus();
  await page.keyboard.press("Enter");
  const first = page.locator(".mark + .card .headline");
  await expect(first).toHaveText("News 20");
  await expect(first).toBeFocused();

  // At the end of the timeline nothing is left to read, and "Undo" is next.
  await page.getByRole("button", { name: "Skip to newest" }).focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Undo" })).toBeFocused();
});

test("a folder opens without loading the page again, and Back returns", async ({ page, reader }) => {
  news(reader);
  reader.entries(reader.source("Photo story", reader.folder("Photo")), 40);
  await page.goto(reader.url);
  await page.evaluate(() => ((window as { kept?: boolean }).kept = true));

  await page.getByRole("link", { name: /^Photo(,|$)/ }).click();
  await expect(page).toHaveURL(`${reader.url}/folder/2`);
  await expect(page).toHaveTitle("Photo");
  await expect(page.locator(".card")).toHaveCount(40);
  await expect(page.locator(".card .source").first()).toHaveText("Photo story");
  await expect(page.getByRole("link", { name: /^Photo(,|$)/ })).toHaveAttribute("aria-current", "page");

  await page.goBack();
  await expect(page).toHaveURL(`${reader.url}/`);
  await expect(page).toHaveTitle("rundschau");
  await expect(card(page, "News 31")).toBeInViewport();
  expect(await page.evaluate(() => (window as { kept?: boolean }).kept)).toBe(true);
});

test("a view whose answer does not come holds up no view after it", async ({ page, reader }) => {
  news(reader);
  reader.entries(reader.source("Photo story", reader.folder("Photo")), 40);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();

  // The folder is asked for, and its answer is held back.
  const asked = new Promise<void>((held) => void page.route("**/api/timeline?folder=*", () => held()));
  await page.getByRole("link", { name: /^Photo(,|$)/ }).click();
  await asked;
  await page.getByRole("link", { name: /^All(,|$)/ }).click();
  await expect(card(page, "News 31")).toBeInViewport({ timeout: 5000 });
});

test("what the reader has passed is reported even when the view is left at once", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();

  // The first report does not reach the server, and the page repeats it after the view is left.
  let lost = 0;
  await page.route("**/api/seen", (route) => (lost++ === 0 ? route.abort() : route.continue()));
  await scrollTo(page, "News 41");
  await expect(card(page, "News 40")).toHaveClass(/seen/);
  await page.getByRole("link", { name: "Sources" }).click();
  await expect.poll(async () => (await reader.unseen())[0]).toBe("News 41");
  expect(lost).toBeGreaterThan(1);
  await expect(page.locator(".sources")).toBeVisible();
});

test("a view that another device has moved on loads again with its next report", async ({ page, reader }) => {
  // So many that the end of the timeline, which also asks, stays far away.
  reader.entries(reader.source("News"), 300);
  await page.goto(reader.url);
  const skip = (on: Page) => on.getByRole("button", { name: "Skip to newest" });
  await expect(skip(page)).toBeVisible();

  const other = await reader.device();
  await other.goto(reader.url);
  await skip(other).click();
  await expect(skip(other)).toBeHidden();
  expect(await reader.unseen()).toEqual([]);

  // What this page passes now is seen already, and the view comes again without unseen entries.
  const cards = (await page.locator("#main").boundingBox())!;
  await page.mouse.move(cards.x + cards.width / 2, 400);
  await page.mouse.wheel(0, 300);
  await expect(skip(page)).toBeHidden();
  await expect(page.locator(".card:not(.seen)")).toHaveCount(0);
});

test("a long timeline does not wait for the server once it has come", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 150);
  await page.goto(reader.url);
  await expect(page.locator(".card").first()).toBeVisible();
  // Longer than the page waits before it says that it waits.
  await page.waitForTimeout(1500);
  await expect(page.locator(".end")).toHaveText("");
});

test("the page says that the server does not answer, and goes on when it answers again", async ({ page, reader }) => {
  news(reader);
  reader.entries(reader.source("Photo story", reader.folder("Photo")), 40);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();
  const status = page.getByRole("status");
  await expect(status).toBeHidden();

  await page.route("**/api/**", (route) => route.abort());
  await scrollTo(page, "News 41");
  await expect(status).toHaveText("The server does not answer");
  await expect(status).toBeInViewport();
  await page.getByRole("link", { name: /^Photo(,|$)/ }).click();
  await expect(page.locator(".end")).toHaveText("Waiting for the server");

  // The report goes first, and the view that waited behind it opens.
  await page.unroute("**/api/**");
  await expect(page.locator(".card")).toHaveCount(40, { timeout: 15_000 });
  await expect(status).toBeHidden();
  expect((await reader.unseen())[0]).toBe("News 41");
});

test("a press that does not reach the server says so, and nothing has changed", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();

  let tries = 0;
  await page.route("**/api/to-newest", (route) => (tries++, route.abort()));
  await page.getByRole("button", { name: "Skip to newest" }).click();
  await expect(page.getByRole("status")).toBeVisible();
  await expect(page.locator(".card:not(.seen)")).toHaveCount(60);
  // Longer than a call that is repeated waits between two tries.
  await page.waitForTimeout(4000);
  expect(tries).toBe(1);

  await page.unroute("**/api/to-newest");
  await page.getByRole("button", { name: "Skip to newest" }).click();
  await expect(page.locator(".card:not(.seen)")).toHaveCount(0);
  await expect(page.getByRole("status")).toBeHidden();
  expect(await reader.unseen()).toEqual([]);
});

test("the entries of the last screen are seen once the end is on the screen", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 3);
  await page.goto(reader.url);
  await expect(page.locator(".card")).toHaveCount(3);
  await expect.poll(reader.unseen).toEqual([]);
  await page.reload();
  await expect(page.locator(".card.seen")).toHaveCount(3);
});

test("a line runs across the end when it marks the last entries", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 3);
  // Too short to be caught in the act, so the page is watched as it starts the line.
  await page.addInitScript(() => {
    const runs: string[] = [];
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args) {
      const run = animate.apply(this, args);
      runs.push(`${this.className}${(run.effect as KeyframeEffect).pseudoElement}`);
      return run;
    };
    Object.assign(window, { runs });
  });
  const runs = () => page.evaluate(() => (window as { runs?: string[] }).runs);
  await page.goto(reader.url);
  await expect.poll(runs).toEqual(["end::before"]);
  await expect.poll(reader.unseen).toEqual([]);

  // Nothing is left to mark, and nothing runs.
  await page.reload();
  await expect(page.locator(".card.seen")).toHaveCount(3);
  expect(await runs()).toEqual([]);

  // Until the reader pulls on past the end. A turn back is no pull.
  // WebKit lets a wheel that no move of the mouse has come before go by.
  await page.mouse.move(200, 200);
  await page.mouse.wheel(0, 100);
  await expect.poll(runs).toEqual(["end::before"]);
  await expect.poll(() => page.evaluate(() => document.getAnimations().length)).toBe(0);
  // Longer than the wheel rests before a new pull.
  await page.waitForTimeout(400);
  await page.mouse.wheel(0, -100);
  await page.waitForTimeout(100);
  expect(await runs()).toEqual(["end::before"]);
});

test("a finger that pulls past the end runs the line once a touch", async ({ reader }) => {
  reader.entries(reader.source("News"), 3);
  const phone = await reader.device({ viewport: { width: 393, height: 760 }, hasTouch: true });
  await phone.goto(reader.url);
  await expect(phone.locator(".card")).toHaveCount(3);
  await expect.poll(reader.unseen).toEqual([]);
  // The line of the last entries has run.
  await expect.poll(() => phone.evaluate(() => document.getAnimations().length)).toBe(0);
  await phone.evaluate(() => {
    Object.assign(window, { runs: 0 });
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args) {
      (window as unknown as { runs: number }).runs++;
      return animate.apply(this, args);
    };
  });

  // WebKit on a computer has no touch events of its own, so the page gets events that look like them.
  const touch = (type: string, y: number) =>
    phone.evaluate(
      ([type, y]) => {
        const event = Object.assign(new Event(type, { bubbles: true }), { touches: [{ clientX: 200, clientY: y }] });
        document.body.dispatchEvent(event);
      },
      [type, y] as const,
    );
  await touch("touchstart", 600);
  await touch("touchmove", 590);
  expect(await phone.evaluate(() => (window as unknown as { runs: number }).runs)).toBe(0);
  for (const y of [570, 540, 500]) await touch("touchmove", y);
  expect(await phone.evaluate(() => (window as unknown as { runs: number }).runs)).toBe(1);
});

test("a timeline without entries sends the reader to the sources", async ({ page, reader }) => {
  const nothing =
    "Nothing has come yet. A source brings the entries published since the day before it was added. Add a source";
  const empty = reader.folder("Empty");
  await page.goto(`${reader.url}/folder/${empty}`);
  await expect(page.locator(".end")).toHaveText(nothing);
  await expect(page.getByRole("button", { name: "Skip to newest" })).toBeHidden();
  await page.getByRole("link", { name: "Add a source" }).click();
  await expect(page).toHaveURL(`${reader.url}/sources`);

  // The page asks for news when it is shown again, and what has come ends as any timeline does.
  await page.goto(reader.url);
  await expect(page.locator(".end")).toHaveText(nothing);
  reader.entries(reader.source("Photo"), 1);
  await expect(async () => {
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(page.locator(".end")).toHaveText("Nothing more has come", { timeout: 1000 });
  }).toPass();
});

test("a tab that is not shown marks nothing as seen until it is shown", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 3);
  // The browser of the tests shows every tab, so the page is told that it is hidden.
  await page.addInitScript(() => {
    let hidden = true;
    Object.defineProperty(document, "hidden", { get: () => hidden });
    Object.assign(window, {
      show() {
        hidden = false;
        document.dispatchEvent(new Event("visibilitychange"));
      },
    });
  });
  let told = 0;
  page.on("request", (request) => {
    if (request.url().endsWith("/api/seen")) told++;
  });
  await page.goto(reader.url);
  await expect(page.locator(".card")).toHaveCount(3);
  await page.waitForTimeout(500);
  expect(told).toBe(0);
  expect(await reader.unseen()).toHaveLength(3);

  await page.evaluate("show()");
  await expect.poll(reader.unseen).toEqual([]);
});

test("what comes under the open menu is seen when the menu has closed", async ({ page, reader }) => {
  const news = reader.source("News");
  reader.entries(news, 1);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(reader.url);
  await expect.poll(reader.unseen).toEqual([]);

  const menu = page.getByRole("button", { name: "menu" });
  await menu.click();
  reader.entries(reader.source("Late"), 2);
  await expect(async () => {
    // The page asks for news at most so often.
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(page.locator(".card")).toHaveCount(3, { timeout: 1000 });
  }).toPass();
  await page.waitForTimeout(300);
  expect(await reader.unseen()).toHaveLength(2);
  await menu.click();
  await expect.poll(reader.unseen).toEqual([]);
});

test("the card at the top edge stays there when the times become dates", async ({ page, reader }) => {
  // Names of several lengths: on a screen of any width a date takes another line after one of them.
  for (let n = 2; n < 8; n++) reader.entries(reader.source(`The Verge - ${"All ".repeat(n)}Posts`), 10, 7);
  await page.setViewportSize({ width: 375, height: 667 });
  await page.clock.install();
  await page.goto(reader.url);
  await expect(page.locator(".card").first()).toBeVisible();
  const at = () =>
    page.evaluate(() => {
      // On a narrow screen the reading area begins under the head.
      const edge = document.querySelector(".top")!.getBoundingClientRect().bottom;
      const card = [...document.querySelectorAll(".card")].find((c) => c.getBoundingClientRect().bottom > edge)!;
      return { card: card.querySelector(".headline")!.textContent, top: card.getBoundingClientRect().top };
    });
  const before = await at();
  const height = () => page.locator(".cards").evaluate((list) => list.getBoundingClientRect().height);
  const low = await height();
  await page.clock.setSystemTime(Date.now() + 24 * 60 * 60 * 1000);
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect.poll(height).toBeGreaterThan(low);
  const after = await at();
  expect(after.card).toBe(before.card);
  expect(Math.abs(after.top - before.top)).toBeLessThan(1);
});

test("the focus never stands behind the bar", async ({ page, reader, browserName }) => {
  reader.entries(reader.source("News"), 60, 30);
  await page.goto(reader.url);
  const first = page.locator(".mark + .card .headline");
  await first.focus();
  // Safari goes through the links with Option held.
  const back = browserName === "webkit" ? "Alt+Shift+Tab" : "Shift+Tab";
  for (let n = 0; n < 12; n++) {
    await page.keyboard.press(back);
    const clear = () =>
      page.evaluate(() => {
        const box = document.activeElement!.getBoundingClientRect();
        return box.top - document.getElementById("bar")!.getBoundingClientRect().bottom;
      });
    await expect.poll(clear).toBeGreaterThanOrEqual(0);
  }
});

test("the pages of a long timeline join without a gap", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 360, 130);
  await page.goto(reader.url);
  await expect(card(page, "News 131")).toBeInViewport();
  await page.mouse.move(400, 400);
  const after = async (wheel: number, cards: string) => {
    await page.mouse.wheel(0, wheel);
    return page.locator(cards).count();
  };
  await expect.poll(() => after(-4000, ".card.seen")).toBe(130);
  await expect.poll(() => after(8000, ".card")).toBe(360);
  const all = Array.from({ length: 360 }, (_, n) => `News ${n + 1}`);
  await expect(page.locator(".card .headline")).toHaveText(all);
});

test("the card at the top edge stays there when the look changes", async ({ page, reader }) => {
  const source = reader.source("News");
  reader.entries(source, 90, 30);
  reader.pictures(source);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();
  await scrollTo(page, "News 20");
  await expect(page.getByRole("button", { name: "Read from here" })).toBeVisible();

  for (const [look, name] of [
    ["small", "list with pictures"],
    ["pictures", "tiles"],
  ] as const) {
    await giveLook(page, name);
    await expect(page.locator(`.card.${look}`)).toHaveCount(90);
    expect(Math.abs(await belowBar(page, "News 20"))).toBeLessThan(2);
  }
  await expect(card(page, "News 29")).toHaveClass(/seen/);

  // Back from the tiles, the first one of the line at the top edge stands there.
  const line = await page.locator(".card").evaluateAll((all) => {
    const top = (card: Element) => Math.round(card.getBoundingClientRect().top);
    const at = all.find((card) => card.textContent!.startsWith("News 20"))!;
    return all.filter((card) => top(card) === top(at)).map((card) => card.querySelector(".headline")!.textContent!);
  });
  expect(line.length).toBeGreaterThan(1);
  expect(line).toContain("News 20");
  await giveLook(page, "list");
  await expect(page.locator(".card.pictures")).toHaveCount(0);
  expect(Math.abs(await belowBar(page, line[0]))).toBeLessThan(2);
  expect((await reader.unseen())[0]).toBe("News 31");
});

test("the line stays in its place when the look changes before the reader has moved", async ({ page, reader }) => {
  const source = reader.source("News");
  reader.entries(source, 90, 30);
  reader.pictures(source);
  await page.goto(reader.url);
  await expect(page.getByRole("button", { name: "Skip to newest" })).toBeVisible();
  for (const look of ["list with pictures", "tiles", "list", "tiles", "list with pictures"] as const) {
    await giveLook(page, look);
    // The scroll of the page itself has been told by then.
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => setTimeout(done))));
    expect(await lineAt(page), look).toBeCloseTo(1 / 6, 2);
    await expect(page.getByRole("button", { name: "Read from here" }), look).toBeHidden();
  }
});

test("a row at the top edge that loses its picture offers no way back", async ({ page, reader }) => {
  const source = reader.source("News");
  reader.entries(source, 90, 30);
  reader.pictures(source);
  let answer = () => {};
  const asked = new Promise<void>((done) => (answer = done));
  await page.route("**/picture", async (route) => {
    await asked;
    await route.fulfill({ status: 404 });
  });
  await page.setViewportSize({ width: 393, height: 852 });
  await page.goto(reader.url);
  await page.evaluate(() => localStorage.setItem("looks", JSON.stringify({ all: "small", own: {} })));
  await page.reload();
  const height = async () => (await card(page, "News 29").boundingBox())!.height;
  const before = await height();
  answer();
  await expect.poll(height).toBeLessThan(before);
  await page.evaluate(() => window.dispatchEvent(new Event("scroll")));
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => setTimeout(done))));
  await expect(page.getByRole("button", { name: "Read from here" })).toBeHidden();
});

test("the card at the top edge stays there when the rows above it turn out to have no picture", async ({
  page,
  reader,
}) => {
  const source = reader.source("News");
  reader.entries(source, 90, 60);
  reader.pictures(source);
  let answer = () => {};
  const asked = new Promise<void>((done) => (answer = done));
  await page.route("**/picture", async (route) => {
    await asked;
    await route.fulfill({ status: 404 });
  });
  await page.goto(reader.url);
  await giveLook(page, "list with pictures");
  await scrollTo(page, "News 50");
  const height = async () => (await card(page, "News 49").boundingBox())!.height;
  const before = await height();
  answer();
  await expect.poll(height).toBeLessThan(before);
  expect(Math.abs(await belowBar(page, "News 50"))).toBeLessThan(2);
});

/** Opens the common timeline in the look with tiles. */
async function openTiles(page: Page, reader: Reader): Promise<void> {
  await page.goto(reader.url);
  await page.evaluate(() => localStorage.setItem("looks", JSON.stringify({ all: "pictures", own: {} })));
  await page.reload();
}

test("a line of tiles that scrolls past the top edge is seen", async ({ page, reader }) => {
  news(reader);
  await openTiles(page, reader);
  await expect(card(page, "News 31")).toBeInViewport();
  // The first tile of the second line of unseen ones.
  const next = await page.locator(".card:not(.seen)").evaluateAll((all) => {
    const top = (card: Element) => card.getBoundingClientRect().top;
    return all.find((card) => top(card) > top(all[0]))!.querySelector(".headline")!.textContent!;
  });
  expect(next).not.toBe("News 32");

  await scrollTo(page, next);
  await expect(card(page, "News 32")).toHaveClass(/seen/);
  await expect(card(page, next)).not.toHaveClass(/seen/);
  await expect.poll(async () => (await reader.unseen())[0]).toBe(next);
});

test("older tiles that join above move none of the others sideways", async ({ page, reader }) => {
  reader.entries(reader.source("News"), 90, 77);
  await openTiles(page, reader);
  await expect(card(page, "News 78")).toBeInViewport();
  const left = async (headline: string) => (await card(page, headline).boundingBox())!.x;
  const lefts = () => page.locator(".card").evaluateAll((all) => all.map((card) => card.getBoundingClientRect().left));

  // The last seen tile ends its line, and the first unseen one begins the next.
  const [last, first, within] = [await left("News 77"), await left("News 78"), await left("News 40")];
  expect(last).toBe(Math.max(...(await lefts())));
  expect(first).toBe(Math.min(...(await lefts())));
  expect(last).toBeGreaterThan(first);

  await page.mouse.move(400, 400);
  const seen = async () => {
    await page.mouse.wheel(0, -4000);
    return page.locator(".card.seen").count();
  };
  await expect.poll(seen).toBe(77);
  expect(await left("News 77")).toBe(last);
  expect(await left("News 40")).toBe(within);
});

test("a card that the top edge cuts does not pass it by becoming shorter", async ({ page, reader }) => {
  const title = "A source with a headline long enough to take two lines beside the side panel";
  reader.entries(reader.source(title), 90, 30);
  await page.setViewportSize({ width: 1000, height: 700 });
  await page.goto(reader.url);
  const at = `${title} 41`;
  await expect(card(page, at)).toBeAttached();
  const height = async () => (await card(page, at).boundingBox())!.height;
  const drawn = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => setTimeout(done))));

  // Ten pixels of the card are left under the edge.
  await wheelBy(page, async () => (await belowBar(page, at)) + (await height()) - 10);
  await drawn();
  const beside = await height();
  await page.getByRole("button", { name: "Side panel" }).click();
  await drawn();
  expect(await height()).toBeLessThan(beside);
  await drawn();
  await expect(card(page, at)).not.toHaveClass(/seen/);
  await expect.poll(async () => (await reader.unseen())[0]).toBe(at);
});

test("the keyboard reads the timeline a card at a time, and what passes the edge is seen", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();
  const atEdge = async (headline: string) => {
    await expect(card(page, headline).locator(".headline")).toBeFocused();
    expect(Math.abs(await belowBar(page, headline))).toBeLessThan(1);
  };

  // The first press goes to the reading position.
  await page.keyboard.press("j");
  await atEdge("News 31");
  await page.keyboard.press("j");
  await atEdge("News 32");
  await expect(card(page, "News 31")).toHaveClass(/seen/);
  await expect.poll(async () => (await reader.unseen())[0]).toBe("News 32");

  // Back changes no mark.
  await page.keyboard.press("k");
  await atEdge("News 31");
  await page.keyboard.press("k");
  await atEdge("News 30");
  await expect(page.getByRole("button", { name: "Read from here" })).toBeVisible();
  expect((await reader.unseen())[0]).toBe("News 32");
});

test("the keyboard opens and bookmarks the card in focus", async ({ page, reader }) => {
  news(reader);
  await page.context().route("https://example.org/**", (route) => route.fulfill({ body: "" }));
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();
  await page.keyboard.press("j");
  const bookmark = card(page, "News 31").getByRole("button", { name: "Bookmark" });
  await page.keyboard.press("s");
  await expect(bookmark).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("s");
  await expect(bookmark).toHaveAttribute("aria-pressed", "false");

  const popup = page.waitForEvent("popup");
  await page.keyboard.press("o");
  expect((await popup).url()).toBe("https://example.org/31");
  await expect(page.locator(".card.opened .headline")).toHaveText(["News 31"]);
});

test("the keys go by their places on the keyboard and leave a field alone", async ({ page, reader }) => {
  news(reader);
  await page.goto(reader.url);
  await expect(card(page, "News 31")).toBeInViewport();
  // "j" with a Russian layout.
  await page.evaluate(() =>
    document.body.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyJ", key: "о", bubbles: true })),
  );
  await expect(card(page, "News 31").locator(".headline")).toBeFocused();

  // "?" lists the keys, and they rest while the list is open.
  await page.keyboard.press("?");
  const keys = page.getByRole("dialog", { name: "Keys" });
  await expect(keys).toContainText("The next card");
  await page.keyboard.press("j");
  await page.keyboard.press("Escape");
  await expect(keys).toBeHidden();
  await expect(card(page, "News 31").locator(".headline")).toBeFocused();
  await expect(card(page, "News 31")).not.toHaveClass(/seen/);

  const field = page.getByRole("textbox", { name: "Headline or source" });
  await field.focus();
  await page.keyboard.press("j");
  await expect(field).toHaveValue("j");
});

test("the keys go from folder to folder and from tag to tag", async ({ page, reader }) => {
  const music = reader.folder("Music");
  const clip = reader.source("Clip", music);
  const lecture = reader.source("Lecture");
  reader.entries(clip, 1);
  reader.entries(lecture, 1);
  reader.tag(clip, "YouTube");
  reader.tag(lecture, "Talks");
  await page.goto(reader.url);
  // The keys go along the links of the side panel, which come after the title.
  await expect(page.locator("#folders a[data-folder]")).toHaveCount(3);

  // The folders, "Default" first, and round again to "All".
  await page.keyboard.press("Shift+J");
  await expect(page).toHaveURL(`${reader.url}/folder/1`);
  await page.keyboard.press("Shift+J");
  await expect(page).toHaveURL(`${reader.url}/folder/${music}`);
  await page.keyboard.press("Shift+J");
  await expect(page).toHaveURL(`${reader.url}/`);
  await page.keyboard.press("Shift+K");
  await expect(page).toHaveURL(`${reader.url}/folder/${music}`);

  // The tags in their order, the tag kept from folder to folder, and none past the last.
  await page.keyboard.press("t");
  await expect(page.locator("#title")).toHaveText("Music · Talks");
  await page.keyboard.press("t");
  await expect(page.locator("#title")).toHaveText("Music · YouTube");
  await page.keyboard.press("Shift+K");
  await expect(page.locator("#title")).toHaveText("Default · YouTube");
  await page.keyboard.press("t");
  await expect(page).toHaveURL(`${reader.url}/folder/1`);
  await page.keyboard.press("Shift+T");
  await expect(page.locator("#title")).toHaveText("Default · YouTube");

  // From another page the first folder is "All".
  await page.goto(`${reader.url}/bookmarks`);
  await expect(page.locator("#folders a[data-folder]")).toHaveCount(3);
  await page.keyboard.press("Shift+J");
  await expect(page).toHaveURL(`${reader.url}/`);
});

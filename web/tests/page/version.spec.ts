import { expect, test } from "./reader.js";

test("a page that the server has replaced loads itself again at the next view", async ({ page, reader }) => {
  await page.goto(reader.url);
  await expect(page.locator("#title")).toHaveText("All");
  await page.evaluate(() => ((window as { old?: boolean }).old = true));
  const old = () => page.evaluate(() => (window as { old?: boolean }).old);

  // From now on the server names another page.
  await page.route("**/api/**", async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), "page-version": "new" } });
  });
  // The view that the reader opens tells the page, and the next one comes with a new load.
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(page.locator("#title")).toHaveText("Bookmarks");
  expect(await old()).toBe(true);
  await page.getByRole("link", { name: "Sources" }).click();
  await expect(page).toHaveURL(/\/sources$/);
  await expect.poll(old).toBeUndefined();
  await expect(page.locator("#title")).toHaveText("Sources");
  // The calls under way end with the test.
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

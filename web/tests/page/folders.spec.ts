import type { Page } from "@playwright/test";
import { expect, test } from "./reader.js";

/** The names of the folders in the side panel, in their order. */
const column = (page: Page) => page.locator("#folders nav a");
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

test("what another device does to the folders reaches the side panel", async ({ page, reader }) => {
  const photo = reader.folder("Photo");
  reader.entries(reader.source("Pictures", photo), 40);
  await page.goto(`${reader.url}/folder/${photo}`);
  await expect(page.locator("#title")).toHaveText("Photo");
  const other = (await reader.device()).request;

  // A page that comes back into sight asks for the folders again.
  await other.patch(`${reader.url}/api/folders/${photo}`, { data: { name: "Photos" } });
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(column(page)).toHaveText(["All", "Default", "Photos"]);
  await expect(page.locator("#title")).toHaveText("Photos");

  // A report tells the timeline that its view has changed, and a folder that is gone gives its place to All.
  await other.delete(`${reader.url}/api/folders/${photo}`);
  const cards = (await page.locator("#main").boundingBox())!;
  await page.mouse.move(cards.x + cards.width / 2, 400);
  await page.mouse.wheel(0, 600);
  await expect(page).toHaveURL(`${reader.url}/`);
  await expect(page.locator("#title")).toHaveText("All");
  await expect(column(page)).toHaveText(["All", "Default"]);
});

test("a folder is added, renamed and moved in the side panel", async ({ page, reader }) => {
  reader.folder("Photo");
  await page.goto(reader.url);
  await expect(column(page)).toHaveText(["All", "Default", "Photo"]);

  await button(page, "Edit folders").click();
  await page.getByPlaceholder("New folder").fill("Music");
  await button(page, "Add").click();
  await expect(button(page, "Music")).toBeVisible();
  await page.getByPlaceholder("New folder").fill("Photo");
  await button(page, "Add").click();
  await expect(page.locator("#folders .note")).toHaveText("Failed: a folder with this name exists");

  await button(page, "Music").click();
  await expect(button(page, "Down")).toBeDisabled();
  await button(page, "Up").click();
  await button(page, "Up").click();
  await expect(button(page, "Up")).toBeDisabled();
  await page.getByLabel("Name of the folder").fill("Listening");
  await page.keyboard.press("Enter");
  await expect(button(page, "Up")).toBeDisabled();
  await button(page, "Done").click();
  await expect(column(page)).toHaveText(["All", "Listening", "Default", "Photo"]);

  await page.reload();
  await expect(column(page)).toHaveText(["All", "Listening", "Default", "Photo"]);
});

test("a change of a folder says at once that the server does not answer", async ({ page, reader }) => {
  reader.folder("Photo");
  await page.goto(reader.url);
  await button(page, "Edit folders").click();
  await button(page, "Photo").click();
  await page.route("**/api/**", (route) => route.abort());
  await page.getByLabel("Name of the folder").fill("Photos");
  await page.keyboard.press("Enter");
  await expect(page.locator("#folders .note")).toHaveText("Failed: the server does not answer");
  await expect(page.getByLabel("Name of the folder")).toHaveValue("Photo");
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

test("the changing of the folders goes on from the keyboard", async ({ page, reader }) => {
  reader.folder("Photo");
  await page.goto(reader.url);
  const press = async (name: string) => {
    await button(page, name).focus();
    await page.keyboard.press("Enter");
  };
  await press("Edit folders");
  await expect(button(page, "Done")).toBeFocused();
  await press("Photo");
  const name = page.getByLabel("Name of the folder");
  await name.fill("Photos");
  await page.keyboard.press("Enter");
  await expect(name).toBeFocused();
  await press("Up");
  await expect(button(page, "Up")).toBeDisabled();
  await expect(button(page, "Down")).toBeFocused();
  await press("Remove");
  await expect(button(page, "Keep")).toBeFocused();
  await press("Keep");
  await expect(button(page, "Remove")).toBeFocused();

  // A new name whose answer comes while the button is held takes no press away.
  await name.fill("Pictures");
  await button(page, "Done").click({ delay: 300 });
  await expect(column(page)).toHaveText(["All", "Pictures", "Default"]);
  await press("Edit folders");
  await press("Done");
  await expect(button(page, "Edit folders")).toBeFocused();
});

test("a folder goes only when the reader confirms it, and its sources move to the default one", async ({
  page,
  reader,
}) => {
  const photo = reader.folder("Photo");
  reader.entries(reader.source("Photo story", photo), 3);
  await page.goto(`${reader.url}/folder/${photo}`);
  await expect(page.locator(".card")).toHaveCount(3);

  await button(page, "Edit folders").click();
  await button(page, "Default").click();
  await expect(button(page, "Remove")).toBeHidden();
  await button(page, "Photo").click();
  await button(page, "Remove").click();
  await expect(page.locator("#folders")).toContainText("Remove Photo? Its sources move to Default.");
  await button(page, "Keep").click();
  await button(page, "Remove").click();
  await button(page, "Remove").click();

  // The folder on the screen is gone, and the common timeline takes its place.
  await expect(page).toHaveURL(`${reader.url}/`);
  await expect(page.locator(".card")).toHaveCount(3);
  await button(page, "Done").click();
  await expect(column(page)).toHaveText(["All", "Default"]);
  await page.getByRole("link", { name: "Sources" }).click();
  await expect(page.locator("section").filter({ hasText: "Default" }).locator(".name")).toHaveText("Photo story");
});

test("the changing of the folders ends when the reader goes to another view", async ({ page, reader }) => {
  await page.goto(reader.url);
  await button(page, "Edit folders").click();
  await expect(button(page, "Done")).toBeVisible();
  await page.getByRole("link", { name: "Bookmarks" }).click();
  await expect(column(page)).toHaveText(["All", "Default"]);
});

test("the list of sources follows a change of the folders", async ({ page, reader }) => {
  reader.source("Photo story", reader.folder("Photo"));
  await page.goto(`${reader.url}/sources`);
  await button(page, "Edit folders").click();
  await button(page, "Photo").click();
  await page.getByLabel("Name of the folder").fill("Pictures");
  await page.keyboard.press("Enter");
  await expect(page.locator("section h2")).toHaveText(["Default", "Pictures"]);
});

test("a folder link that is followed from the keyboard keeps the focus", async ({ page, reader }) => {
  reader.folder("Tech");
  await page.goto(reader.url);
  const tech = page.getByRole("link", { name: "Tech", exact: true });
  await tech.focus();
  await page.keyboard.press("Enter");
  await expect(tech).toHaveAttribute("aria-current", "page");
  await expect(tech).toBeFocused();

  // Behind the menu of a narrow screen the focus goes back to the button of the menu.
  await page.setViewportSize({ width: 390, height: 844 });
  const menu = page.getByRole("button", { name: "menu" });
  await menu.click();
  const all = page.getByRole("link", { name: "All", exact: true });
  await all.focus();
  await page.keyboard.press("Enter");
  await expect(menu).toHaveAttribute("aria-expanded", "false");
  await expect(menu).toBeFocused();
});

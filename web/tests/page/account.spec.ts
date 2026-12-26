import type { Page } from "@playwright/test";
import { expect, test } from "./reader.js";

const PASSWORD = "a long password";

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const field = (page: Page, name: string) => page.getByLabel(name, { exact: true });
const signInShown = (page: Page) => expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
/** The rows of the devices on the account page. */
const devices = (page: Page) => page.locator(".item").filter({ hasText: "last used" });

async function newPassword(page: Page, password: string, again = password): Promise<void> {
  await field(page, "New password").fill(password);
  await field(page, "The new password again").fill(again);
}

/** Takes up the invitation of a new reader. */
async function join(page: Page, link: string, name: string): Promise<void> {
  await page.goto(link);
  await field(page, "Name").fill(name);
  await newPassword(page, PASSWORD);
  await button(page, "Join").click();
  await expect(page).toHaveTitle("rundschau");
}

async function signIn(page: Page, name: string, password: string): Promise<void> {
  await field(page, "Name").fill(name);
  await field(page, "Password").fill(password);
  await button(page, "Sign in").click();
}

test("a device that is not signed in gets the sign-in and nothing of a reader", async ({ browser, reader }) => {
  reader.entries(reader.source("News"), 2);
  const page = await browser.newPage();
  for (const view of ["/", "/sources", "/bookmarks", "/account"]) {
    await page.goto(`${reader.url}${view}`);
    await expect(page).toHaveTitle("Sign in - rundschau");
    await signInShown(page);
    await expect(page.getByRole("link", { name: "Sources" })).toBeHidden();
    await expect(page.locator(".card, .item")).toHaveCount(0);
  }
  await signIn(page, "Owner", "not the password");
  await expect(page.locator(".note")).toHaveText("Failed: wrong name or password");
  await page.close();
});

test("a reader comes by an invitation, and signs in again with the name and the password", async ({
  browser,
  page,
  reader,
}) => {
  await page.goto(`${reader.url}/account`);
  await expect(page).toHaveTitle("Account - rundschau");
  await button(page, "Invite a reader").click();
  await expect(page.locator(".account")).toContainText("Send this link to the new reader");
  const link = await field(page, "Link").inputValue();
  expect(link).toMatch(/\/join\/[0-9a-f]{64}$/);

  const hers = await browser.newPage();
  await hers.goto(link);
  await expect(hers).toHaveTitle("Invitation - rundschau");
  await field(hers, "Name").fill("Ada");
  await newPassword(hers, PASSWORD, "another password");
  await button(hers, "Join").click();
  await expect(hers.locator(".note")).toHaveText("Failed: the two passwords differ");
  await newPassword(hers, PASSWORD);
  await button(hers, "Join").click();
  await expect(hers).toHaveURL(`${reader.url}/`);

  await hers.getByRole("link", { name: "Account" }).click();
  await expect(devices(hers)).toContainText(["this device"]);
  await expect(hers.getByRole("heading", { name: "Readers" })).toBeHidden();
  await hers.locator("#tools").getByRole("button", { name: "Sign out" }).click();
  await signInShown(hers);
  await signIn(hers, "ada", PASSWORD);
  await expect(hers.getByRole("link", { name: "Account" })).toBeVisible();

  // The link works once.
  await hers.goto(link);
  await expect(hers.locator(".door")).toContainText("This invitation is no longer valid");
  await page.reload();
  await expect(page.locator(".item").filter({ hasText: "Ada" })).toHaveCount(1);
  await hers.close();
});

test("each reader has folders and a timeline of their own", async ({ browser, page, reader }) => {
  reader.entries(reader.source("News", reader.folder("Photo")), 2);
  const hers = await browser.newPage();
  await join(hers, await reader.invite(), "Ada");
  const folders = (of: Page) => of.getByRole("navigation", { name: "Feeds" }).getByRole("link");
  await expect(folders(hers)).toHaveText(["Default"]);
  await expect(hers.locator(".end")).toBeVisible();
  await expect(hers.locator(".card")).toHaveCount(0);

  await page.goto(reader.url);
  await expect(folders(page)).toHaveText(["Default", "Photo"]);
  await expect(page.locator(".card")).toHaveCount(2);
  await hers.close();
});

test("a new password takes the place of the old one and signs the other devices out", async ({ browser, reader }) => {
  const [mac, phone] = [await browser.newPage(), await browser.newPage()];
  await join(mac, await reader.invite(), "Ada");
  await phone.goto(reader.url);
  await signIn(phone, "Ada", PASSWORD);
  await expect(phone.getByRole("link", { name: "Account" })).toBeVisible();

  await mac.goto(`${reader.url}/account`);
  await expect(devices(mac)).toHaveCount(2);
  await field(mac, "Current password").fill("not the password");
  await newPassword(mac, "another password");
  await button(mac, "Change the password").click();
  await expect(mac.locator("form .note")).toHaveText("Failed: the current password is wrong");
  await field(mac, "Current password").fill(PASSWORD);
  await button(mac, "Change the password").click();
  await expect(mac.locator(".told")).toHaveText("The password is changed, and the other devices are signed out.");
  await expect(devices(mac)).toHaveCount(1);

  await phone.reload();
  await signIn(phone, "Ada", PASSWORD);
  await expect(phone.locator(".note")).toHaveText("Failed: wrong name or password");
  await signIn(phone, "Ada", "another password");
  await expect(phone.getByRole("link", { name: "Account" })).toBeVisible();
  await mac.close();
  await phone.close();
});

test("a device is signed out from another, and all of them at once", async ({ browser, reader }) => {
  const [mac, phone] = [await browser.newPage(), await browser.newPage()];
  await join(mac, await reader.invite(), "Ada");
  await phone.goto(reader.url);
  await signIn(phone, "Ada", PASSWORD);
  await expect(phone.getByRole("link", { name: "Account" })).toBeVisible();

  await mac.goto(`${reader.url}/account`);
  await expect(devices(mac)).toHaveCount(2);
  await devices(mac).filter({ hasNotText: "this device" }).getByRole("button", { name: "Sign out" }).click();
  await expect(devices(mac)).toHaveCount(1);
  // The page that is open there shows the sign-in with the next thing it asks.
  await phone.getByRole("link", { name: "Sources" }).click();
  await signInShown(phone);

  await button(mac, "Sign out everywhere").click();
  await signInShown(mac);
  await mac.close();
  await phone.close();
});

test("a device has one row however often it signs in, and the name that the reader gives it", async ({
  browser,
  reader,
}) => {
  const [mac, work] = [await browser.newPage(), await browser.newPage()];
  await join(mac, await reader.invite(), "Ada");
  await work.goto(reader.url);
  await signIn(work, "Ada", PASSWORD);
  await expect(work.getByRole("link", { name: "Account" })).toBeVisible();

  await mac.goto(`${reader.url}/account`);
  await expect(devices(mac)).toHaveCount(2);
  const other = devices(mac).filter({ hasNotText: "this device" });
  await button(mac, "Rename").and(other.getByRole("button")).click();
  await field(mac, "Name of the device").fill("Work");
  await button(mac, "Done").click();
  await expect(other).toHaveText(/^Work.+ on .+, last used /);

  // It signs out and in again, and is the same device.
  await work.goto(`${reader.url}/account`);
  await work.locator("#tools").getByRole("button", { name: "Sign out" }).click();
  await signInShown(work);
  await mac.reload();
  await expect(devices(mac)).toHaveCount(1);
  await signIn(work, "Ada", PASSWORD);
  await expect(devices(work)).toHaveCount(2);
  await expect(devices(work).filter({ hasText: "this device" })).toContainText("Work, this device");
  await mac.close();
  await work.close();
});

test("the owner gives a reader a link for a new password, and removes a reader", async ({ browser, page, reader }) => {
  const hers = await browser.newPage();
  await join(hers, await reader.invite(), "Ada");
  await page.goto(`${reader.url}/account`);
  const row = page.locator(".item").filter({ hasText: "Ada" });
  await expect(page.locator(".item").filter({ hasText: "Owner, the owner" })).toHaveCount(1);

  await row.getByRole("button", { name: "Link for a new password" }).click();
  await expect(page.locator(".account")).toContainText("Send this link to Ada, to choose a new password.");
  const other = await browser.newPage();
  await other.goto(await field(page, "Link").inputValue());
  await expect(field(other, "Name")).toHaveValue("Ada");
  await expect(field(other, "Name")).not.toBeEditable();
  await newPassword(other, "another password");
  await button(other, "Set the password").click();
  await expect(other).toHaveURL(`${reader.url}/`);
  // The devices that knew the old password are signed out.
  await hers.reload();
  await signInShown(hers);

  await row.getByRole("button", { name: "Remove" }).click();
  await expect(row).toContainText("Remove Ada? Their sources, folders and bookmarks go.");
  await row.getByRole("button", { name: "Keep" }).focus();
  await page.keyboard.press("Enter");
  // The row keeps the focus when its buttons change.
  await expect(row).toBeFocused();
  await row.getByRole("button", { name: "Remove" }).click();
  await row.getByRole("button", { name: "Remove" }).click();
  await expect(row).toHaveCount(0);
  await other.reload();
  await signInShown(other);
  await hers.close();
  await other.close();
});

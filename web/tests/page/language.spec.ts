import { expect, test } from "./reader.js";

test.describe("in a browser that asks for Russian", () => {
  test.use({ locale: "ru-RU" });

  test("the interface, the dates and the reasons of the server are in Russian", async ({ page, reader, browser }) => {
    const news = reader.source("News");
    reader.entries(news, 3);
    reader.failing(news, 48, "timed out");
    await page.goto(reader.url);
    await expect(page.locator("html")).toHaveAttribute("lang", "ru");
    await expect(page.locator("#title")).toHaveText("Все");
    await expect(page.getByRole("button", { name: "Тема: как в системе" })).toBeVisible();
    await expect(page.locator(".build")).toHaveText(/^Версия \d/);

    await page.getByRole("link", { name: "Источники" }).click();
    await expect(page.locator(".failing")).toHaveText(/^ошибка с \d{1,2} \S+, \d\d:\d\d: время ожидания истекло$/);

    // The sign-in, and what the server says of a wrong password.
    const door = await browser.newPage({ locale: "ru-RU" });
    await door.goto(reader.url);
    await door.getByRole("textbox", { name: "Имя" }).fill("Owner");
    await door.getByRole("textbox", { name: "Пароль" }).fill("not the password");
    await door.getByRole("button", { name: "Войти" }).click();
    await expect(door.locator(".note")).toHaveText("Не удалось: неверное имя или пароль");
  });
});

test("the language chosen by its flag holds on this device", async ({ page, reader }) => {
  await page.goto(reader.url);
  await page.getByRole("button", { name: "Language: English" }).click();
  await page.getByRole("button", { name: "Deutsch" }).click();
  await expect(page.getByRole("button", { name: "Sprache: Deutsch" })).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("lang", "de");
  await expect(page.locator("#title")).toHaveText("Alle");
  await page.reload();
  await expect(page.locator("#title")).toHaveText("Alle");

  const other = await reader.device({ locale: "en-GB" });
  await other.goto(reader.url);
  await expect(other.locator("#title")).toHaveText("All");
});

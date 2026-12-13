import { defineConfig, devices } from "@playwright/test";

const page = /page\/.*\.spec\.ts/;

export default defineConfig({
  testDir: "tests",
  fullyParallel: true,
  forbidOnly: true,
  reporter: "line",
  projects: [
    // The rules of the page that need no browser.
    { name: "rules", testMatch: /rules\/.*\.spec\.ts/ },
    { name: "chromium", testMatch: page, use: devices["Desktop Chrome"] },
    { name: "firefox", testMatch: page, use: devices["Desktop Firefox"] },
    { name: "webkit", testMatch: page, use: devices["Desktop Safari"] },
  ],
});

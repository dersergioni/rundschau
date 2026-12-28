import { type BrowserContext, type BrowserContextOptions, type Page, test as base } from "@playwright/test";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

/**
 * A server of its own for one test, with a database that the test fills.
 * The browser of the test is signed in as the owner, whose name is Owner.
 */
export type Reader = {
  /** The address of the server. */
  url: string;
  /** Makes an invitation for a new reader, as the owner does, and gives its link. */
  invite(): Promise<string>;
  /** A page on another device of the owner: a browser of its own that is signed in, with the options of its screen. */
  device(options?: BrowserContextOptions): Promise<Page>;
  /** Adds a folder after the others and gives its id. The folder "Default" is there from the start, with the id 1. */
  folder(name: string): number;
  /** Adds a source to a folder and gives its id. */
  source(title: string, folder?: number): number;
  /** Gives a source a tag. */
  tag(source: number, name: string): void;
  /**
   * Adds entries to a source, a minute apart, the last one a minute ago,
   * with the headlines "<title of the source> 1" and so on, which the
   * search finds. The first `seen` of them are seen, in their order.
   */
  entries(source: number, count: number, seen?: number): void;
  /** Makes each entry of a source a Short of YouTube, at "https://www.youtube.com/shorts/<n>", hidden while the reader hides them. */
  shorts(source: number): void;
  /** Gives each entry of a source a discussion elsewhere, at "https://example.net/discussion/<n>". */
  discussed(source: number): void;
  /** Gives each entry of a source a description, "About <headline>" and what is to follow it. */
  described(source: number, more?: string): void;
  /** Gives each entry of a source a picture that the server keeps already. */
  pictures(source: number): void;
  /** Makes the fetching of a source fail since so many hours, with the error. */
  failing(source: number, hours: number, error: string): void;
  /** The headlines of the unseen entries of the common timeline, as the server gives them. */
  unseen(): Promise<string[]>;
};

const SERVER = join(import.meta.dirname, "../../../target/debug/rundschau");
const PICTURE = join(import.meta.dirname, "picture.jpg");

/** The name of the file in which the server keeps the picture of an address, as `src/picture.rs` has it. */
function keptAs(address: string): string {
  return `${createHash("sha256").update(address).digest("hex")}.jpg`;
}

function freePort(): Promise<number> {
  return new Promise((found) => {
    const probe = createServer();
    probe.listen(0, "127.0.0.1", () => {
      const { port } = probe.address() as { port: number };
      probe.close(() => found(port));
    });
  });
}

async function answers(url: string): Promise<void> {
  for (let tries = 0; tries < 100; tries++) {
    if (
      await fetch(url).then(
        (r) => r.ok,
        () => false,
      )
    )
      return;
    await new Promise((done) => setTimeout(done, 50));
  }
  throw new Error("the server did not start; `cargo build` builds it");
}

/** The token of the owner's session, and the cookie that shows it. */
const TOKEN = "owner";
const COOKIE = `session=${TOKEN}`;

export const test = base.extend<{ reader: Reader }>({
  reader: async ({ context, browser }, use) => {
    const dir = mkdtempSync(join(tmpdir(), "rundschau-"));
    const file = join(dir, "test.db");
    const url = `http://127.0.0.1:${await freePort()}`;
    const server = spawn(SERVER, [], {
      env: { RUNDSCHAU_DB: file, RUNDSCHAU_LISTEN: new URL(url).host },
      stdio: "ignore",
    });
    await answers(url);

    const db = new DatabaseSync(file);
    const now = Math.floor(Date.now() / 1000);
    // The owner has the id 1 and is signed in on the browser of the test. No password fits theirs.
    db.prepare("UPDATE reader SET name = 'Owner', name_key = 'owner', password = '' WHERE id = 1").run();
    db.prepare("INSERT INTO device (id, reader_id, mark_hash, kind, used_at) VALUES (1, 1, '', 'The test', ?)").run(
      now,
    );
    db.prepare("INSERT INTO session (device_id, token_hash, used_at) VALUES (1, ?, ?)").run(
      createHash("sha256").update(TOKEN).digest("hex"),
      now,
    );
    const session = { name: "session", value: TOKEN, url };
    await context.addCookies([session]);
    const devices: BrowserContext[] = [];

    let place = 0;
    await use({
      url,
      async invite() {
        const invited = await fetch(`${url}/api/readers`, { method: "POST", headers: { cookie: COOKIE } });
        const { token } = await invited.json();
        return `${url}/join/${token}`;
      },
      async device(options = {}) {
        const device = await browser.newContext(options);
        devices.push(device);
        await device.addCookies([session]);
        return device.newPage();
      },
      folder(name) {
        const added = db
          .prepare(
            "INSERT INTO folder (reader_id, name, position) VALUES (1, ?, (SELECT MAX(position) + 1 FROM folder))",
          )
          .run(name);
        return Number(added.lastInsertRowid);
      },
      source(title, folder = 1) {
        // A feed that is not due is not fetched, so the test alone decides what it holds.
        const feed = db
          .prepare("INSERT INTO feed (feed_url, fetched_at, next_fetch_at) VALUES (?, ?, ?)")
          .run(`https://example.org/${encodeURIComponent(title)}`, now, now + 365 * 24 * 60 * 60);
        const added = db
          .prepare("INSERT INTO source (reader_id, feed_id, title, folder_id, added_at) VALUES (1, ?, ?, ?, ?)")
          .run(feed.lastInsertRowid, title, folder, now);
        return Number(added.lastInsertRowid);
      },
      tag(source, name) {
        db.prepare("INSERT INTO source_tag (source_id, tag) VALUES (?, ?)").run(source, name);
      },
      entries(source, count, seen = 0) {
        const { title, feed_id } = db.prepare("SELECT title, feed_id FROM source WHERE id = ?").get(source) as {
          title: string;
          feed_id: number;
        };
        const put = db.prepare(
          // The pages of the articles do not exist, and are taken as asked for their pictures.
          `INSERT INTO entry (feed_id, id_in_feed, link, headline, description, published_at, arrived_at, time, page_asked)
           VALUES (?, ?, ?, ?, '', ?, ?, ?, 1)`,
        );
        const show = db.prepare("INSERT INTO timeline (reader_id, entry_id, time, seen) VALUES (1, ?, ?, ?)");
        const index = db.prepare("INSERT INTO headline_index (rowid, words) VALUES (?, ?)");
        for (let n = 1; n <= count; n++) {
          const time = now - (count - n + 1) * 60;
          const entry = put.run(feed_id, String(n), `https://example.org/${n}`, `${title} ${n}`, time, time, time);
          show.run(entry.lastInsertRowid, time, n <= seen ? ++place : null);
          index.run(entry.lastInsertRowid, `${title} ${n}`.toLowerCase());
        }
      },
      shorts(source) {
        const feed = "(SELECT feed_id FROM source WHERE id = ?)";
        db.prepare(
          `UPDATE entry SET link = 'https://www.youtube.com/shorts/' || id_in_feed WHERE feed_id = ${feed}`,
        ).run(source);
        // As the server marks a Short that arrives while the reader hides them.
        db.prepare(
          `UPDATE timeline SET hidden = NOT (SELECT shorts FROM reader WHERE id = 1)
           WHERE reader_id = 1 AND entry_id IN (SELECT id FROM entry WHERE feed_id = ${feed})`,
        ).run(source);
      },
      discussed(source) {
        db.prepare(
          `UPDATE entry SET discussion_link = 'https://example.net/discussion/' || id_in_feed
           WHERE feed_id = (SELECT feed_id FROM source WHERE id = ?)`,
        ).run(source);
      },
      described(source, more = "") {
        db.prepare(
          "UPDATE entry SET description = 'About ' || headline || ? WHERE feed_id = (SELECT feed_id FROM source WHERE id = ?)",
        ).run(more, source);
      },
      pictures(source) {
        const ofSource = "feed_id = (SELECT feed_id FROM source WHERE id = ?)";
        db.prepare(`UPDATE entry SET picture = 'https://example.org/picture/' || id WHERE ${ofSource}`).run(source);
        const kept = db.prepare(`SELECT picture FROM entry WHERE ${ofSource}`).all(source) as { picture: string }[];
        mkdirSync(`${file}.pictures`, { recursive: true });
        for (const { picture } of kept) copyFileSync(PICTURE, join(`${file}.pictures`, keptAs(picture)));
      },
      failing(source, hours, error) {
        db.prepare(
          "UPDATE feed SET failing_since = ?, failures = 1, error = ? WHERE id = (SELECT feed_id FROM source WHERE id = ?)",
        ).run(now - hours * 60 * 60, error, source);
      },
      async unseen() {
        const opened = await fetch(`${url}/api/timeline`, { headers: { cookie: COOKIE } }).then((r) => r.json());
        return opened.unseen.map((card: { headline: string }) => card.headline);
      },
    });

    for (const device of devices) await device.close();
    db.close();
    // A server that has died has no exit to wait for.
    if (server.exitCode === null) {
      server.kill();
      await new Promise((done) => server.once("exit", done));
    }
    rmSync(dir, { recursive: true });
  },
});

/** Gives the list on the screen a look, with presses of the switch that goes through them in turn. */
export async function giveLook(page: Page, look: "list" | "list with pictures" | "tiles"): Promise<void> {
  const next = page.getByRole("button", { name: /^Look: / });
  while ((await next.getAttribute("aria-label")) !== `Look: ${look}`) await next.click();
}

export { expect } from "@playwright/test";

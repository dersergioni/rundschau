# rundschau

A minimalist feed reader you host yourself: one binary, one SQLite file, reading in the browser.

rundschau, German for a review of the news, shows the entries of your RSS and Atom feeds as one timeline. You read it forward from the place where you stopped, and what you scroll past counts as seen.

- Feeds found by the address of a site or a YouTube channel, each with how often it posts.
- Each article once, whichever of your sources brings it.
- Folders and tags, each with the number of its unseen entries. A folder unfolds into its sources, and each source has a timeline of its own. A folder that you read on its own, such as the news, can stay out of the common timeline.
- A search as you type, which finds sources by their names and headlines by their words, in any form of the word in English, German and Russian.
- Hide rules, which keep the headlines with the words that you give out of the timelines.
- Bookmarks, and the articles you have opened shown fainter.
- A compact list or tiles with pictures, a light and a dark theme, on a computer, a tablet and a phone. On a phone the buttons lie at the lower edge, under the thumb.
- Reading from the keyboard: j and k from card to card, and ? for the other keys.
- The interface in English, German, French and Russian.
- Accounts for the few people you invite, each with their own sources.
- Import and export of the sources as OPML.
- A copy of the database every day.

What it is meant to do is in `docs/01 Functions.md`, and how it is built in `docs/02 Architecture.md`.

## Download

Each version on the [Releases page](https://github.com/dersergioni/rundschau/releases) has the server for Linux on x86-64, built on Ubuntu 24.04: one file with the page inside, which runs after `chmod +x`. It needs glibc 2.38 or later, as in Ubuntu 24.04 or Debian 13. On older systems, and on macOS and other Unix systems, the server is built from the code. The second number of a version grows when the reader gets a new function, and the third with fixes and small changes of the look. A version with `-beta` in its name is for trial.

## Build and run

Rust 1.89 or later and Node.js 24 are needed. The page is TypeScript, which `build.rs` compiles and builds into the server program.

```sh
# Once: the TypeScript compiler for the page.
npm install --prefix web

cargo run --release
```

`cargo install --path .` builds the same program and puts it on the `PATH` as `rundschau`, one file with the page inside.

The page is then at `http://localhost:4780`. Other devices of the home network open it at the IP address of this machine, or at its name ending in `.local`, with the same port: the server refuses other names, except the one in `RUNDSCHAU_ADDRESS`. It needs Safari, Chrome or Firefox from the middle of 2024 or later.

At its first start the server prints a link at which the owner chooses a name and a password. The owner invites the other readers on the account page. An invitation link begins with the address at which the owner has the page open, so for a reader on another device the owner opens the page at an address that device reaches. An owner who has forgotten the password stops the server and runs `rundschau link NAME` with the same `RUNDSCHAU_DB` and `RUNDSCHAU_ADDRESS`, which prints a link for a new one. `rundschau version` prints the version and the commit that the program is built from, with a `+` after a commit whose tracked files had changes; the side panel of the page shows the same.

Five environment variables change the defaults:

- `RUNDSCHAU_DB`: the path of the database file, `rundschau.db` in the current folder by default.
- `RUNDSCHAU_LISTEN`: the address to listen on, `0.0.0.0:4780` by default.
- `RUNDSCHAU_PICTURES`: the folder of the pictures, the path of the database with `.pictures` after it by default.
- `RUNDSCHAU_ADDRESS`: the public address of the server, such as `https://reader.example`, none by default. With it the server also answers requests that name it so, and prints its links with that address. With an `https` address a device shows the token of its session over HTTPS only.
- `RUNDSCHAU_SECOND`: with any value, the server is a second one on the database of another, for example to try a version before it takes the place of the running one. It shows the page and takes what the readers do there. The feeds, the copies and the clearing of old pictures stay with the first server. It does not change the schema of the database, and does not start when its version needs another one.

Once a day, and before a new version changes the schema of the database, the server copies the database into the folder beside it whose name ends in `.backups`, and keeps the last seven copies, each named by the time it was made, in seconds since 1970. To bring a copy back, stop the server, delete the files beside the database whose names end in `-wal` and `-shm` if they are there, and copy the copy over the database.

## On a server

The server itself speaks plain HTTP, so on its own it belongs on a home network. On a machine of the internet, a web server such as nginx takes the HTTPS connections and hands the requests on to rundschau, which listens on the machine only and knows its public address:

```sh
RUNDSCHAU_LISTEN=127.0.0.1:4780 RUNDSCHAU_ADDRESS=https://reader.example rundschau
```

With `MALLOC_ARENA_MAX=2` in its environment the server holds less memory. The memory that it takes to open a picture is freed afterwards, but by default it stays with the program, spread over many heaps. With one reader the server held 450 MB after six hours by default, and 90 MB after fifteen hours with two heaps.

## Update

Stop the server, put the file of the new version in the place of the old one, and start it again. When it starts, the server names its version and commit in the line that gives its address. Built from the code, the new version comes with `git pull`, `npm install --prefix web` and a new build. At its start the server brings the database to the new schema, and copies it into `.backups` before that. An older version does not open a database that a newer one has changed, so going back takes that copy.

## Tests

The server has its tests in Rust. The page has two kinds, both run by Playwright: the rules of the timeline, the addresses and the names, which need no browser, and the page itself against a server of its own in Chromium, Firefox and WebKit.

```sh
cargo test

# Once: the three browsers. On Linux, --with-deps also installs the libraries they need.
npx --prefix web playwright install chromium firefox webkit

npm test --prefix web
```

## Layout

- `build.rs`: compiles the page and lists its files for the server, and names the version and the commit.
- `src/main.rs`: the start of the server, its settings from the environment, and the commands `link` and `version`.
- `src/store.rs`, `src/store/`: the database. `store.rs` opens the file, runs the migrations and keeps the store on a thread of its own. Its modules: `timeline.rs` every rule about what a timeline holds, with the bookmarks and the search, `folders.rs` the folders, `hide_rules.rs` the hide rules, `sources.rs` the sources with their tags, `feeds.rs` the fetches of the feeds, the entries that they bring and their pictures, and `readers.rs` the readers with their sessions and invitations.
- `src/fetch.rs`: the fetcher.
- `src/http.rs`: the HTTP client, which asks only hosts of the public internet.
- `src/find.rs`: the finder of the feeds of a site.
- `src/opml.rs`: the OPML file in which the sources leave and come in.
- `src/feed.rs`, `src/text.rs`: the parser, and what the server reads out of HTML: plain text, the pictures and the feeds that a page names.
- `src/words.rs`: the words of a headline as the search compares them.
- `src/picture.rs`: the pictures of the entries, downloaded, made small and kept.
- `src/backup.rs`: the copies of the database, one a day and one before a change of the schema.
- `src/sign_in.rs`: the hashes of passwords and tokens, and the count of tries.
- `src/address.rs`: the public address of the server.
- `src/api.rs`, `src/api/`: the HTTP interface. `api.rs` holds every route, the check that a request comes from the server's own page, and the errors that the page sees. Its modules: `timeline.rs` the timelines with the pictures of their entries, the search and the bookmarks, `sources.rs` the sources with their folders and tags, the OPML file and what the timelines hide, `account.rs` the sign-in, the account and the readers, and `page.rs` the files of the page.
- `src/testing.rs`: what the tests share.
- `migrations/`: the schema and its later changes, as numbered steps that run when the server starts.
- `vendor/feed-rs`: feed-rs 3.1.0 with the changes to its code that `vendor/feed-rs.patch` shows, without the files that its tests read.
- `web/src`: the page. `main.ts` starts it, `shell.ts` draws what every view shares, `folders.ts` the column of folders, `tags.ts` the tags under it, `unseen.ts` the numbers of unseen entries beside both, `panel.ts` narrows the side panel, `router.ts` gives each view its address, `door.ts` shows the sign-in and the page of an invitation, `account.ts` the account, `sources.ts` the sources, `hidden.ts` what the timelines hide, `bookmarks.ts` the bookmarks, `search.ts` the field that searches a timeline, `found.ts` what it finds, `names.ts` finds sources by their names, `card.ts` the row of an entry, `dom.ts` the elements, buttons and fields that the views share, `looks.ts` the looks of the timelines, `theme.ts` the colour theme, `language.ts` the language of the interface, with the dictionary of each other language in `words/`, `flags.ts` the flags that choose it, `keys.ts` the keys that read the lists of cards, `time.ts` the times of the entries, `timeline/model.ts` holds the rules of a timeline and `timeline/view.ts` shows it. `api.ts` makes the calls to the server, and `turn.ts` keeps those about the marks of entries in order.
- `web/static`: the files of the page that are served as they are. The typeface is JetBrains Mono, cut down to Latin and Cyrillic letters. Browsers keep its files for a year, so a new cut takes new file names.
- `web/tests`: the tests of the page.

## License

rundschau is under the MIT license, in `LICENSE`. JetBrains Mono in `web/static/fonts` has the SIL Open Font License 1.1 and feed-rs in `vendor/feed-rs` the MIT license, each in a file beside it.

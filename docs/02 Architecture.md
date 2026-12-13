# Architecture

How rundschau is built. What it does for the reader is in `01 Functions.md`.

## Principles

- The server is one program, and all its data is one SQLite file. Copying that file after the server has stopped moves or backs up everything. After a crash the newest changes wait in the file beside it whose name ends in `-wal`, until the server starts and stops once more. The pictures of the entries lie in a folder beside it, which can be deleted at any time: the server downloads a missing picture again.
- Everything that the reader marks or sets lives on the server, so every device shows the same. The exception is what belongs to a screen: the theme, the hidden side panel and the looks of the timelines, which each browser keeps for itself.
- The feeds and their entries are common to the readers. Everything else belongs to one reader: the sources, the folders, the timeline with its marks and the bookmarks. A reader reaches nothing of another, and the server answers only a device that is signed in.
- The server never decides what is worth reading. It orders entries by time and by nothing else.
- Nothing becomes seen without the reader. An entry is marked by the reader's scrolling, by the end of the timeline on the screen or by the "skip to newest" button, and by nothing else.
- Content from a feed is untrusted. The server stores its text as plain text and keeps only `http` and `https` links, and the page shows that text as text, never as HTML.

## Parts

The page runs in the browser. The other parts are modules of the one server program.

- **Fetcher:** asks each feed that a reader has as a source every 20 minutes, once for all its readers, and downloads it only when it has changed. Every request has a time limit and a size limit and names rundschau as its sender. When a feed fails or its site asks for a pause, the fetcher asks less often, but it never gives a feed up. A feed address comes from outside, so the fetcher asks only hosts of the public internet, never the machine of the server or its local network, and it connects to them directly, without a proxy. The machine's own address towards the internet is not public either, nor are, with IPv6, the addresses of the network that it stands in.
- **Parser:** turns a feed into entries. It reads a field that holds HTML as text, cuts long fields and takes the newest 500 entries of a feed.
- **Store:** the SQLite file, with a full-text index over the headlines. The server writes each word into it as its stem, so that a search finds the other forms of the word: the Russian stem of a word in Cyrillic letters, and both the German and the English stem of one in Latin letters. A word of up to three letters stays as it is. The schema changes through numbered migrations that run when the server starts. The store has a thread of its own. The other parts send it jobs, and each job sees the store in one state.
- **Pictures:** downloads the picture of an entry when a page first asks for it, from a public address and within a size limit as the fetcher does, and within ten seconds, and keeps it as a JPEG of at most 800 pixels on a side. A picture smaller than 100 pixels on a side is a sign and not a picture, and one that needs more than 100 MB of memory is not opened. An address that gives no picture is noted with the entry and not asked again, and a download that fails for another reason is tried again after ten minutes. For an entry whose feed gives no picture, or one that is a sign or is not there, it reads the page of the article, up to 1 MB, for the picture that the page names for a link to it (`og:image` or `twitter:image`). The page is asked once, and what it named is kept with the entry. Up to eight downloads and two openings of a picture go at once, apart, so that slow sites do not hold up the opening. A picture leaves the folder a month after it was kept, and one that is asked for later is downloaded again.
- **Finder:** finds the feeds of a site and describes each of them.
- **Sign-in:** a reader signs in with a name and a password, of which the server keeps an Argon2id hash. The device then keeps a random token in a cookie that the scripts of a page cannot read, and the server keeps a SHA-256 hash of the token, so a copy of the database opens no session. A session lasts for 90 days after its last use. After five tries in a row without the right password a name waits a quarter of an hour, and so does a reader who changes the password and gives a wrong old one. An invitation is a token of the same kind at the end of a link: it holds once, for a week, and lets its reader choose a password, and a name when the reader has none.
- **API:** HTTP with JSON, used by the page. The server answers a request that names it by a number, by `localhost`, by a name that ends in `.local` or by its public address, and the API only its own page, so that another site open in the reader's browser can neither read nor change anything. Apart from the sign-in and the page of an invitation, the API answers only a request that comes with the token of a session, and with what belongs to the reader of that session.
- **Page:** the web page, whose files are built into the server program. Each view and each list has an address of its own, so the Back button and the bookmarks of the browser work. A shell stays on the screen while the views change inside it, and the page is not loaded again. Every answer of the server names the version of its page, and a page that the server has replaced loads itself again when the reader goes to another view or comes back to the page, or when its timeline is to be loaded again. A device that is not signed in is shown the sign-in in place of the views, and at the link of an invitation its page. The rules of a timeline live apart from what shows it, so they are tested without a browser. A call that the server does not answer shows a line under the view, kept in sight at the lower edge of the screen, which goes with the next answer. A view asks for what it shows until the server answers. A change that the reader makes is tried once, and when it fails, the place of the change says so. The reader uses Safari, and the page has to work in Chrome and Firefox as well: its tests run in all three. It needs a browser from the middle of 2024 or later, since its styles use the CSS functions `light-dark()` and `round()`.

## Data

- **Reader:** the name, the hash of the password, whether the reader is the owner, and whether the timelines show the Shorts of YouTube. Every database has its owner from the start, at first without a name and a password.
- **Session** and **invitation:** the hash of a token, with the reader it belongs to. A session also has the name of its device and the times of the sign-in and of the last use, an invitation the time until which it holds.
- **Feed:** the address, the site and the state of fetching. A feed is fetched while a reader has it as a source.
- **Source:** a feed as one reader has it, with the title, the folder and the tags.
- **Entry:** one item of one feed. It has an id inside the feed, a link, a headline, a description cut to a few hundred characters, a time of publication, a time of arrival at the server and, on a discussion site, the link to the discussion. A discussion is one that goes on elsewhere than on the page of the article: the comments under the article of a blog are none. An entry with a discussion has no description, since what its feed puts there is about the discussion. It also has the address of its picture when the feed gives one: the widest media file that is a picture, else the widest thumbnail, else an enclosed picture, else the first picture in its text. The id identifies it. When the feed gives none, the link and the headline together do, and the description when both are absent. Some sites give an entry a new id when they change it: an entry with a new id and the link of a stored entry of the same feed is that entry when it also has its time of publication or its headline, unless the feed lists the link more than once. A feed that lists one entry at a time under one link, such as a comic of the day, so gives a new entry each time. Other sites change the link as well, and the time of publication stays: an entry with a new id and the time of a stored entry of the same feed is that entry, when no other stored entry has this time, the feed lists the time once, and the feed has stopped listing the stored entry. On a discussion site the id names the discussion, so there an article that is discussed again is a new entry. A changed entry replaces the stored text and keeps its place and its marks. For each reader who has its feed as a source, an entry is in the timeline or kept for the search only, and it carries the reader's seen mark with its place in the order of seeing, the bookmark and the hidden mark.
- **Folder** and **tag**, as `01 Functions.md` describes them.

Times are stored in UTC and shown in the time zone of the device.

## The timeline

- An entry is placed by its time of publication, fixed when it arrives. When the feed gives no time, one in the future or one before 1970, the time of arrival stands in. Entries with the same time keep the order of arrival.
- A view shows the seen entries in the order in which they were seen, and after them the unseen entries in the order of their time. The order of seeing is one for all views. The page opens at the reading position, the border between the two, with the last seen entries still in sight above it. With less than a screen of unseen entries the page stands at its end, and the border is lower on the screen. A line stands at the border until the page loads the view again.
- A new entry enters the timeline of every reader who has its feed as a source.
- Nothing is inserted into what the reader has passed: an entry that arrives late, with an early time, comes first among the unseen ones.
- While the reader scrolls, the page reports the entries above the top edge. Reports go one at a time and in order. One that the server has not answered is sent again until it is, and what the page asks after it waits for it. The server gives each entry the next place in the order of seeing, and a report about an entry already seen changes nothing.
- With every answer the server names the last entry that has arrived. The "skip to newest" button sends that name back, and the server marks as seen every unseen entry of the view that had arrived by then, in the order of their time, and remembers which entries it marked. It refuses a page that has missed a change of the view, which may hold entries that the page has not shown, and the page loads the view again. An undo returns them to unseen, and the server refuses it once another entry has been seen.
- The "read from here" button names the entry at the top edge. The server returns to unseen that entry and every entry of the view that was seen after it, and an earlier press of "skip to newest" can no longer be undone.
- Only the reader's scrolling moves a card past the top edge. When the layout changes, the page keeps the top card in its place, and new entries appear below the edge. Tiles pass the edge a line at a time. The tiles above the line of the reading position fill their lines from the end, so older ones that join above them move none of them sideways.
- The page asks the server what has changed when it comes back into use, when the reader reaches the end, and with each report. It adds new entries after the ones it shows, and it loads the view again when another device has moved the reading position.
- The timeline of a folder shows the entries of the sources that are in it now, and a tag narrows a timeline to the sources that carry it now.
- Every view leaves out the entries that carry the hidden mark. While the reader hides the Shorts of YouTube, the entries whose link begins with `https://www.youtube.com/shorts/` carry it: the mark is set when such an entry arrives and changed when the reader hides or shows the Shorts. The seen marks stay as they are, so the unseen ones come back unseen.
- Kept for the search only are the entries of a new source that are older than its first 24 hours or carry no time, the hidden entries, and the unseen entries of a removed source.
- The timeline ends with a line that says nothing more has come. The last entries cannot pass the top edge, so the page reports every entry it shows once that line is on the screen. Those entries are dimmed the next time the page loads the view.

## Finding feeds

For the address of a site the finder takes the feeds that the site's page declares. When the page declares none, it tries the common feed addresses, such as `/feed` and `/rss`. An address that is itself a feed gives that feed. A YouTube channel page declares its feed like any other site. The finder fetches the candidates, twelve at most, and describes each: the kind comes from its title and address, the date of the last post and the posts per week from the dates of its entries. The oldest fifth of the entries is not counted for the pace, since a feed often keeps an old entry among the new ones. A candidate that gives no feed, or a feed without entries, is left out. Candidates with the same entries, such as the RSS and Atom forms of one feed, are shown as one.

## Where it runs

- At home the server runs on a computer of the home network, and the other devices open the page over that network.
- On a machine of the internet the readers open it at a public address, over HTTPS, and sign in there. A web server in front of it, such as nginx, takes the HTTPS connections and hands the requests on with the name that the browser asked for. The server itself listens on that machine only, knows its public address, and tells a device to show the token of its session over HTTPS only.
- The program names its version and the commit that it is built from, which `build.rs` takes from git: on the page, at its start in the line that gives its address, and with `rundschau version`. A plus after the commit marks a build whose tracked files differ from it.
- A server whose owner has no password prints, when it starts, a link at which the owner chooses a name and a password. The command `rundschau link NAME`, run while the server is stopped, prints such a link for a reader who has come: the way back in for an owner who has forgotten the password.

## Backups

Once a day, and before a new version changes the schema, the server writes a copy of the database, whole and consistent, into a folder beside it, and keeps the last seven. The copy is read through a connection of its own, and the store goes on meanwhile. A copy is a database file of its own: put in the place of the database while the server is stopped, and without the `-wal` and `-shm` files beside it, it brings back the day it was made on. The pictures are not copied, the server downloads them again.

## Language

The server is written in Rust, with tokio, axum for HTTP, reqwest for fetching, feed-rs for parsing, rusqlite for SQLite, and argon2 and sha2 for the hashes of the sign-in. feed-rs is kept in the repository with two changes to its reading of Atom: a feed with an empty or oddly typed text field is still read, and an escaped bracket in a text stays text. The page is written in TypeScript without a framework.

## Not built yet

A hide rule marks the matching entries as hidden when they arrive, and the unseen ones when the rule is made.

Matching puts the entries of several sources about the same event on one card, with one entry shown and the others folded under it. Its rules:

- A new entry joins only an unseen card that holds no entry of the same source.
- Entries match when they link to the same article. Matching by the meaning of the text, through embeddings that also work across languages, comes only after a trial on collected entries finds more right matches than wrong ones.
- An entry that joins after its card was shown, or after a press of "skip to newest", starts a card of its own, so that nothing becomes seen without having been shown.

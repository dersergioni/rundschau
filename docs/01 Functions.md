# Functions

rundschau, German for a review of the news, is a program for reading feeds. It runs on the server of its owner, for the owner and the few readers whom the owner invites. A feed is the file in which a site lists its latest entries, each with a headline, a link, a date and a short description. RSS, Atom and JSON Feed are its formats. The reader subscribes to feeds, and each subscribed feed is a source. The entries of the sources appear as cards in a timeline on a web page, in an ordinary browser tab on Mac, iPhone and iPad. An app for iPhone and iPad does the same as the page.

It is not a public service: nobody signs up, and every choice here serves the one who reads. It has few functions, and each has to work well: the page is fast and strict in look, with nothing decorative. How it is built is in `02 Architecture.md`.

## Look

- The page carries the name rundschau and its logo. The logo is a half circle over a horizon, for rund and Schau. The horizon is the line of the reading position: the grey half circle above it is what is seen, and the black lines below it are what waits.
- The product has one colour of its own, a green. It marks the reading position, in the logo and in a timeline, and a tint of it lies under a bookmarked entry.
- The interface is in English, German, French and Russian, with the dates and times written as each language writes them. It speaks the first language of the browser that it has, else English. A flag beside the switch of the theme shows the language and opens the list of all four, each with its flag and its own name, and the choice holds for the device. Names stay as they were given, the folder Default among them.
- The page is light or dark with the setting of the device, until the reader chooses one of the two on the page.
- The page is laid out for a Mac, an iPad and an iPhone, the last two both upright and on their side.
- The side panel has four groups: the bookmarks, the feeds, the tags and the other pages. The feeds are the common timeline and, under it, the folders. On a wide screen one button narrows the panel to a column of signs and widens it again. The narrow panel has the bookmarks, the common timeline with its number, the sources, the account, the theme and the language, and a sign that lays the whole panel over the page until the reader chooses a view, presses Escape or presses beside it. The head of the page stays as it is, and so do the cards where the screen has room for them in its middle beside the panel. The choice is kept. On a narrow screen the head of the page holds only the name of the product and that of the view, and the switches and buttons of the view lie at the lower edge, under the thumb. A button at the left end there opens the panel over the page.
- The side panel ends with a small line: the version and the commit that the server is built from, linked to that commit on GitHub.
- Each kind of thing has a form of its own. A field is a plain filled place, a line parts the rows of a list, and the name of a folder over its sources is large. A button is its word, in a blue-green that sets it apart from the text and from the names that lead to other pages, and in the bar a dot parts two buttons. A button with a sign in place of a word has the colour of the text. The button that finishes a step is filled, and the one that removes is red.
- The look is of one family with Haus of Chords, the chord reference of the same author: its typeface, its colours and its strict grid.

## Reading

- There are three kinds of view: the common timeline of all sources, the timeline of one folder and the timeline of one source.
- The name of a source, on a card and in the list of sources, opens its timeline. The way back of the browser leads to where the reader was.
- A folder in the side panel unfolds at the press of the arrow beside its name and shows its sources in the order of their names, each with the number of its unseen entries and as a link to its timeline. While a tag is chosen, a folder shows only the sources that carry it. A folder is folded at first, and each device keeps which ones the reader has unfolded.
- A tag in the side panel narrows the timeline or the bookmarks on the screen to the sources that carry it, and the title names both, as "Music · YouTube" or "Bookmarks · YouTube". From another view, and from the timeline of a source, it narrows the common timeline. The tag stays while the reader goes from folder to folder, from source to source and to the bookmarks and back, until a second press on it takes it away.
- The Shorts of YouTube stay out of the timelines until the reader shows them on the tab "Hidden" of the page of the sources. The search finds them among the past entries.
- A hide rule keeps out of the timelines the entries whose headline has every word of the rule, in any form of the word, as the search finds them: the rule "выборы" hides "На выборах" as well. A new rule hides the unseen entries, and the seen ones stay. When the reader removes a rule, the entries that it hid come back unseen, unless another rule hides them. The search finds the hidden entries among the past ones. The rules stand on the same tab, under the box of the Shorts.
- An article that several sources bring stands once, under the source that brought it first, and the timeline of another of them does not show it. The search finds it once too. When the reader removes that source before the article is seen, it shows under the next one. Two links name one article when they differ only in the `utm_` marks by which sites count where their readers come from.
- A timeline shows each entry as a card.
- A timeline is chronological, with no ranking.
- Each folder and each tag in the side panel has the number of its unseen entries, and so has the common timeline. The numbers follow the scrolling at once, and within a quarter of a minute what the feeds bring and what another device does. A folder is counted under the tag that narrows the timeline on the screen, and a tag in the folder on the screen, so each number tells what a press on the name opens. Beside the bookmarks the tags have no numbers, since a press on one opens no timeline there.
- It opens at the reading position, the border between the seen and the unseen entries, and reads forward in time.
- An entry becomes seen when its card scrolls past the top edge of the screen. When the end of the timeline is on the screen, every entry on the screen is seen, and a line in the colour of the reading position runs across the end and fades. Those entries stay bright until the timeline opens again, so that no card dims while the reader reads it. It runs again each time the reader pulls on past the end. Opening the article does not mark it.
- Seen marks are shared by all devices and all views: an entry seen in the timeline of a folder is seen in the common timeline too.
- Seen entries stay above the reading position, dimmed, in the order in which they were seen. Scrolling up rewinds through them.
- A line marks the place where the reader stopped the last time. The timeline opens with it a sixth of the way down the screen, under the end of the last seen entries, so that what waits fills the rest.
- Scrolling up changes no mark. After scrolling back the reader can press "read from here", which returns to unseen every entry below the top edge of the screen.
- A "skip to newest" button, shown while the view has unseen entries, marks the whole backlog of the view as seen. The skipped entries stay above the reading position like any seen entry. The press can be undone until the next entry is seen. Above the reading position "read from here" takes the place of the undo button. On a phone the bar at the lower edge is one line, and "skip to newest" gives way where it has no room beside the other buttons.
- A timeline without entries says so, and, unless it is that of one source, links to the page of the sources.

## Cards

- A click opens the article on its own site, in a new tab.
- Every list of cards is read from the keyboard as well. "j" brings the next card to the top edge of the screen with the focus on it, so that the card before it passes the edge as with scrolling, and "k" brings the previous one. The first press goes to the reading position when its line is on the screen. "o" opens the article of the card in focus, as Enter does, and "s" bookmarks it or takes the bookmark away. Shift with "j" and "k" goes to the next and the previous folder, "All" first and round again past the last, and "t" with and without Shift goes along the tags, with the timeline without a tag past the last one. The tag stays from folder to folder, as with a press in the side panel. "?" lists the keys. The keys go by their places, so they work in any layout of the keyboard, and do nothing while the reader writes in a field.
- A timeline and the list of bookmarks have three looks. The first is a list, with the headline in full and the source, the time and the tags of the source under it, as "Computerphile · 09:55 · #YouTube". The second is the same list with a small picture at the end of each row. On a wide screen a row of it has the beginning of the description under the headline, in two lines at most, and on a phone it has none. A row without a picture is all text, and so is one whose picture turns out not to be there. The third is a grid of tiles, as many in a line as the screen has room for. A tile shows the picture of the entry above the same text. The picture is the one that the feed gives, else, also when that one is not there, the one that the page of the article names for a link to it. A tile without a picture has the beginning of the description in its place. The place of a picture has its size before the picture arrives, so a picture that comes moves nothing.
- The reader chooses the look for each timeline and for the bookmarks with one button among those of the view. It goes through the three looks in turn, and its sign shows the present one. Each device keeps its own looks. After a change of the look a small button beside it gives the look to all timelines and to the bookmarks. On a screen with room for it nothing in the head moves when the look changes. A list that the reader has not set has the look that was last given to all, the first one until then.
- The server downloads a picture when a page first shows it, makes it small and keeps it. It asks the page of an article for its picture at that moment too, once. The sites hear from the server and never from the reader's device.
- An entry from a discussion site such as Lobsters or Hacker News is one card with two links, to the article and to the discussion. What such a feed puts in the place of a description is about the discussion and is not shown.
- An entry can be bookmarked on its card, and the bookmarks make a list of their own, the last bookmarked first. In a timeline a bookmarked entry stands out as a whole. A bookmark stays when its source is removed, and has no tag then.
- An entry whose article the reader opens from its card, with a click on the headline or the picture, also with the middle button, is fainter than a seen one and says "watched" in the upper left corner of its card, on every device. The mark stays. An article opened from the menu of the browser, as by a long press on a phone, leaves none.
- A short video says "short" in the same corner, beside "watched" once it is opened. The Shorts of YouTube are the short videos that the program knows.
- One button of the list of bookmarks takes away the bookmarks of the watched entries at once, and while a tag is chosen only those that the list shows. "Undo" in its place puts them back in their places, until the reader leaves the list or presses the button again.

## Search

- The search field of a timeline searches the headlines of that timeline while the reader types: those of the folder and the tag that are chosen or those of the source, and in the common timeline those of all sources that the reader has or had. Where the screen has no room for the field, a button opens it.
- A headline is found when it has every word of the search, in any form of the word: "выборы" finds "выборов" as well. The last word is found by its beginning, until a space ends it.
- The sources of the timeline are searched too, by the beginnings of the words in their names. Those found stand above the headlines, five at most, each with the number of its unseen entries and as a link to its timeline.
- What is found takes the place of the timeline, the newest first. The entries that wait in the timeline are bright there and the others dimmed. With the field empty, or with the way back of the browser, the timeline opens again at the reading position. A search marks nothing as seen. While the cursor is still in the field, as between two words, the end of the timeline on the screen marks nothing either.
- The words stay in the field when the reader goes to another folder or tag. The name of a source opens its timeline without them.
- The past entries are searched as well, the seen ones and those that never were in the timeline, and no entry is ever deleted. A box beside the field leaves them out, on each device separately.

## Sources

- A source is added by the address of its site or YouTube channel, and rundschau finds its feeds itself. The address of a feed is taken as well.
- Each feed found is shown with its origin (the address itself, declared by the site, or found at a common address), its kind (articles, section, or comments), posts per week, the date of the last post and the three latest headlines. The reader adds the ones wanted, each into the folder that is chosen.
- A new source brings into the timeline, as unseen, its entries published in the 24 hours before it was added. Its older entries are kept for the search only.
- The title of a source comes from its feed, and the reader can change it.
- The sources leave with their folders and tags as an OPML file, the format in which feed readers pass on their sources, and the sources of such a file come in. Each goes into the folder of its name, which is made when the reader has none, and one outside folders goes into the default folder. A new source keeps the title and the tags that the file gives it, and its entries come with the next round of fetching. A source that the reader has already stays as it is.
- A field over the list of sources narrows it to those with the typed words in the title, the address or the tags. Beside it a folder can be chosen, and a tag, or the sources without one. Each folder there has its name and the number of its sources over it, and they stay in sight while the reader goes through them.
- The button "Edit" beside a source in the list opens it for a change of its title, its folder or its tags, or to remove it. A source is removed only after the reader has confirmed it.
- Every source is in exactly one folder. A source added without a folder goes into the default folder, which always exists. When a folder is removed, its sources move to the default folder.
- A box beside the name of a folder on the page of the sources keeps the folder out of the common timeline, for one that the reader reads on its own, such as the news. Its entries then wait in the folder and in their sources, and the number of the common timeline leaves them out. The common timeline with a tag shows them, and so does its search.
- The button "Edit" beside the folders in the side panel lets the reader create, rename and remove them and put them in an order of the reader's own. A new folder comes last. A folder is removed only after the reader has confirmed it. The changing ends with "Done", or when the reader goes to another view.
- A source can carry any number of tags, names that cross the folders. The opened source shows every tag of the reader as a switch, and a field gives it a new one. A tag is there while a source carries it.
- The list of sources shows for each the date of its last entry and, when fetching has failed for more than a day, the error. It also shows when one of the reader's feeds was last fetched and when the last backup succeeded.
- A removed source is no longer fetched. Its seen entries stay above the reading position, and its unseen entries are kept for the search only. A source that is added again takes up its old entries, and the unseen ones return to the timeline as for a new source.

## Readers

- Each reader has sources, folders, a timeline with its seen marks, bookmarks and the marks of the opened articles of their own, and sees nothing of another reader.
- A reader signs in with a name and a password, once on each device. Names that differ only in the case of their letters are one name. The device stays signed in while it is used, and for 90 days after its last use.
- On the account page a reader changes the password, which signs the other devices out, sees the devices that are signed in, and signs out one of them or all. Each device has one row, however often it has signed in, with the time of its last use. The reader can give it a name, by which two computers with the same browser are told apart, and the name stays when the device signs out and in again. A browser counts as a device: another browser on the same computer is another one, and so is a private window or a browser whose data of the site was cleared.
- The server has an owner, its first reader. The owner invites a reader with a link that works once, within a week, and the new reader chooses a name and a password there. There is no other way in.
- The owner gives a reader who has forgotten the password a link for a new one, and removes a reader with all that is theirs.

## Left out

- A built-in article reader
- Summaries

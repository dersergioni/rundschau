-- Times are Unix seconds in UTC. The feeds and their entries are common to
-- all readers, and each reader has their own sources, folders, timeline and
-- bookmarks.

-- A reader without a password has not come yet: an invitation lets them
-- choose it, and a name with it. name_key is the name in small letters, by
-- which two names are one. rev grows with every change of the seen marks or
-- of what a view of the reader holds, apart from new arrivals. undo_first
-- and undo_last are the places that the reader's last press of "Skip to
-- newest" gave out. shorts tells whether the timelines show the Shorts of
-- YouTube.
CREATE TABLE reader (
    id         INTEGER PRIMARY KEY,
    name       TEXT,
    name_key   TEXT    UNIQUE,
    password   TEXT,
    is_owner   INTEGER NOT NULL DEFAULT 0,
    rev        INTEGER NOT NULL DEFAULT 0,
    undo_first INTEGER NOT NULL DEFAULT 0,
    undo_last  INTEGER NOT NULL DEFAULT 0,
    shorts     INTEGER NOT NULL DEFAULT 0
);

-- A device that has signed in. The device keeps a token, and the file the
-- hash of it.
CREATE TABLE session (
    id         INTEGER PRIMARY KEY,
    reader_id  INTEGER NOT NULL REFERENCES reader (id),
    token_hash TEXT    NOT NULL UNIQUE,
    device     TEXT    NOT NULL,
    created_at INTEGER NOT NULL,
    used_at    INTEGER NOT NULL
);

CREATE INDEX session_reader ON session (reader_id);

-- A link that lets its reader choose a password once.
CREATE TABLE invitation (
    reader_id  INTEGER PRIMARY KEY REFERENCES reader (id),
    token_hash TEXT    NOT NULL UNIQUE,
    expires_at INTEGER NOT NULL
);

-- The folders of a reader stand by position. The default one takes a source
-- added without a folder.
CREATE TABLE folder (
    id         INTEGER PRIMARY KEY,
    reader_id  INTEGER NOT NULL REFERENCES reader (id),
    name       TEXT    NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    position   INTEGER NOT NULL DEFAULT 0,
    UNIQUE (reader_id, name)
);

CREATE UNIQUE INDEX folder_default ON folder (reader_id) WHERE is_default = 1;

-- An address that the server asks, once for all the readers who have it as
-- a source.
CREATE TABLE feed (
    id            INTEGER PRIMARY KEY,
    feed_url      TEXT    NOT NULL UNIQUE,
    site_url      TEXT,
    etag          TEXT,
    last_modified TEXT,
    next_fetch_at INTEGER NOT NULL,
    fetched_at    INTEGER,
    failing_since INTEGER,
    failures      INTEGER NOT NULL DEFAULT 0,
    error         TEXT
);

-- A feed as one reader has it: under a title, in a folder. A removed source
-- stays for the entries that the reader has seen or bookmarked.
CREATE TABLE source (
    id        INTEGER PRIMARY KEY,
    reader_id INTEGER NOT NULL REFERENCES reader (id),
    feed_id   INTEGER NOT NULL REFERENCES feed (id),
    title     TEXT    NOT NULL,
    folder_id INTEGER NOT NULL REFERENCES folder (id),
    added_at  INTEGER NOT NULL,
    removed   INTEGER NOT NULL DEFAULT 0,
    UNIQUE (reader_id, feed_id)
);

CREATE INDEX source_feed ON source (feed_id) WHERE removed = 0;

-- The tags of a source: names that cross the folders. A tag is there while
-- a source carries it.
CREATE TABLE source_tag (
    source_id INTEGER NOT NULL REFERENCES source (id),
    tag       TEXT    NOT NULL,
    PRIMARY KEY (source_id, tag)
) WITHOUT ROWID;

-- The id of an entry grows in the order of arrival. time is published_at,
-- or arrived_at when the feed gave no time or one in the future. picture is
-- the address that the feed gives with the entry, and picture_failed the
-- last one of them that gave no picture. page_picture is the address that
-- the page of the article names, for an entry without a picture from its
-- feed: page_asked is 1 once the page was asked for it.
CREATE TABLE entry (
    id              INTEGER PRIMARY KEY,
    feed_id         INTEGER NOT NULL REFERENCES feed (id),
    id_in_feed      TEXT    NOT NULL,
    link            TEXT,
    discussion_link TEXT,
    headline        TEXT    NOT NULL,
    description     TEXT    NOT NULL,
    published_at    INTEGER,
    arrived_at      INTEGER NOT NULL,
    time            INTEGER NOT NULL,
    picture         TEXT,
    picture_failed  TEXT,
    page_picture    TEXT,
    page_asked      INTEGER NOT NULL DEFAULT 0,
    UNIQUE (feed_id, id_in_feed)
);

-- An entry that a feed lists again under a new id is known by its link or
-- by its time of publication.
CREATE INDEX entry_link ON entry (feed_id, link);
CREATE INDEX entry_published ON entry (feed_id, published_at);
-- A new source brings the entries of its last day, and the list of sources
-- shows when each one last brought an entry.
CREATE INDEX entry_time ON entry (feed_id, time);

-- The words of the headlines, for the search. A row has the id of its
-- entry. The server writes the words in the forms under which they are
-- found, which SQL cannot work out.
CREATE VIRTUAL TABLE headline_index USING fts5 (words, tokenize = 'unicode61 remove_diacritics 0');

-- The entries in the timeline of a reader. The others are kept for the
-- search only. time is the time of the entry, the place among the unseen
-- ones. seen is the place in the reader's order of seeing, NULL while
-- unseen. hidden is 0 for an entry that the views show, 1 for a Short of
-- YouTube while the reader hides the Shorts, and 2 for a copy: an article
-- that another source of the reader brought before.
CREATE TABLE timeline (
    reader_id INTEGER NOT NULL REFERENCES reader (id),
    entry_id  INTEGER NOT NULL REFERENCES entry (id),
    time      INTEGER NOT NULL,
    seen      INTEGER,
    hidden    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (reader_id, entry_id)
) WITHOUT ROWID;

CREATE INDEX timeline_unseen ON timeline (reader_id, hidden, time, entry_id) WHERE seen IS NULL;
CREATE UNIQUE INDEX timeline_seen ON timeline (reader_id, seen) WHERE seen IS NOT NULL;

CREATE TABLE bookmark (
    reader_id INTEGER NOT NULL REFERENCES reader (id),
    entry_id  INTEGER NOT NULL REFERENCES entry (id),
    at        INTEGER NOT NULL,
    PRIMARY KEY (reader_id, entry_id)
) WITHOUT ROWID;

CREATE INDEX bookmark_at ON bookmark (reader_id, at, entry_id);

-- The owner of the server is there from the start.
INSERT INTO reader (id, is_owner) VALUES (1, 1);
INSERT INTO folder (reader_id, name, is_default, position) VALUES (1, 'Default', 1, 1);

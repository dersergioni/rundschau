-- The hide rules of a reader. words is the rule as the reader wrote it, and
-- query the FTS5 query of headline_index that finds the headlines with
-- those words, which the server writes. The timeline marks an unseen entry
-- that a rule hides with hidden = 1, as a hidden Short.
CREATE TABLE hide_rule (
    id        INTEGER PRIMARY KEY,
    reader_id INTEGER NOT NULL REFERENCES reader (id),
    words     TEXT    NOT NULL,
    query     TEXT    NOT NULL,
    UNIQUE (reader_id, query)
);

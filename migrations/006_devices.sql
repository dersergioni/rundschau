-- A device is known again by a mark that it keeps after the reader has signed
-- out, and the file keeps the hash of it. The sessions of before tell of no
-- mark, so they go, and every reader signs in once more.
DROP TABLE session;

-- `kind` is what the device says of itself, such as "Safari on Mac", and
-- `name` what the reader calls it, if anything.
CREATE TABLE device (
    id        INTEGER PRIMARY KEY,
    reader_id INTEGER NOT NULL REFERENCES reader (id),
    mark_hash TEXT    NOT NULL,
    kind      TEXT    NOT NULL,
    name      TEXT,
    used_at   INTEGER NOT NULL,
    UNIQUE (reader_id, mark_hash)
);

-- A sign-in on a device. The device keeps a token, and the file the hash of
-- it. A device has several when it signs in at two addresses of the server.
CREATE TABLE session (
    id         INTEGER PRIMARY KEY,
    device_id  INTEGER NOT NULL REFERENCES device (id),
    token_hash TEXT    NOT NULL UNIQUE,
    used_at    INTEGER NOT NULL
);

CREATE INDEX session_device ON session (device_id);

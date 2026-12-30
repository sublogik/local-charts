CREATE TABLE story (
    id INTEGER PRIMARY KEY,
    owner BLOB NOT NULL,
    source TEXT NOT NULL,
    external TEXT NOT NULL,
    published INTEGER NOT NULL,
    received INTEGER NOT NULL,
    title TEXT NOT NULL CHECK(length(title) > 0),
    search TEXT NOT NULL,
    read INTEGER NOT NULL DEFAULT 0,
    UNIQUE(owner, source, external)
);
CREATE INDEX timeline ON story(owner, published DESC, id DESC);
CREATE TABLE subject (
    story INTEGER NOT NULL REFERENCES story(id),
    topic TEXT NOT NULL,
    ticker TEXT,
    PRIMARY KEY(story, topic)
) WITHOUT ROWID;
CREATE INDEX topic_stories ON subject(topic, story);
CREATE TABLE body (
    story INTEGER PRIMARY KEY REFERENCES story(id),
    text TEXT NOT NULL,
    link TEXT
);
PRAGMA user_version = 1;

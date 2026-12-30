-- Titles and tickers are folded in Rust. A line break cannot occur in
-- either field, so a phrase never matches across two separate fields.
CREATE VIEW searchable AS
SELECT s.id,
       s.search || char(10) || coalesce((
           SELECT group_concat(folded, char(10))
           FROM subject WHERE story = s.id
       ), '') AS entry
FROM story s;

-- The workspace bundles SQLite with FTS5. Do not duplicate the titles or
-- store any article body in the index. Rebuild existing private history once.
CREATE VIRTUAL TABLE terms USING fts5(
    entry, content='', contentless_delete=1, tokenize='trigram case_sensitive 1'
);
INSERT INTO terms(rowid, entry) SELECT id, entry FROM searchable;
PRAGMA user_version = 3;

//! Private local history, separate from user documents, backups and sync.
//! Only a News worker owns a connection. No page or read mark crosses login boundaries.
use crate::model::news::{
    Article, Context, Cursor, Headline, Link, MAX_BODY, MAX_HEADLINES, MAX_SEARCH, MAX_TAGS,
    MAX_TITLE, Page, Seek, Source, Story, StoryId, Symbol, Topic, plain, valid_ticker, valid_time,
};
use rusqlite::{Connection, Error, OptionalExtension, Result, TransactionBehavior, params};
use std::{collections::HashSet, path::Path};

pub struct Archive {
    db: Connection,
    owner: [u8; 32],
}

/// Which results on screen may have changed in a committed batch.
/// A repeated delivery can advance receipt time without touching any view.
#[derive(Default)]
pub(crate) struct Edits {
    pub added: bool,
    pub revised: Vec<i64>,
}

pub struct Filter<'a> {
    /// None is the market. An empty watchlist must never become the market.
    pub symbols: Option<&'a [Symbol]>,
    /// Local ticker labels for filing chips. These never widen the scope.
    pub labels: Option<&'a Context>,
    pub sources: &'a [Source],
    pub search: &'a str,
    pub unread: bool,
}

impl Archive {
    pub fn open(directory: &Path, owner: [u8; 32]) -> Result<Self> {
        let archive = Self::init(Connection::open(directory.join("news.sqlite"))?, owner)?;
        // Change the journal only after accepting the file version. A reader
        // of the previous page must not block a mark or a new batch. Read
        // marks, unlike downloaded headlines, cannot be recovered from a feed.
        archive.db.pragma_update(None, "journal_mode", "WAL")?;
        archive.db.pragma_update(None, "synchronous", "FULL")?;
        Ok(archive)
    }

    #[cfg(test)]
    pub(crate) fn memory(owner: [u8; 32]) -> Self {
        Self::init(Connection::open_in_memory().unwrap(), owner).unwrap()
    }

    #[cfg(test)]
    pub(crate) fn query_only(&self, on: bool) {
        self.db.pragma_update(None, "query_only", on).unwrap();
    }

    fn init(mut db: Connection, owner: [u8; 32]) -> Result<Self> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = tx.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?;
        match version {
            0 => tx.execute_batch(include_str!("schema.sql"))?,
            1..=3 => {}
            _ => return Err(Error::InvalidQuery),
        }
        if version < 3 {
            install_search(&tx, version)?;
        }
        tx.commit()?;
        Ok(Self { db, owner })
    }

    /// A duplicate in the tape and history, or the same story for a second
    /// contract, adds associations without resetting read state or the body.
    pub(crate) fn ingest(&mut self, stories: &[Story], received: i64) -> Result<Edits> {
        self.merge(stories, received, true)
    }

    /// This request can predate a live correction even if the clock read
    /// the same millisecond twice. Keep the correction on a tie. In contrast,
    /// successive frames on the same live stream arrive in a known order.
    pub(crate) fn reply(&mut self, stories: &[Story], started: i64) -> Result<Edits> {
        self.merge(stories, started, false)
    }

    fn merge(&mut self, stories: &[Story], received: i64, replace_ties: bool) -> Result<Edits> {
        let mut edits = Edits::default();
        if stories.is_empty() {
            return Ok(edits);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO story (owner, source, external, published, title, search, received)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(owner,source,external) DO UPDATE SET
                    published=excluded.published, title=excluded.title, search=excluded.search,
                    received=excluded.received
                 WHERE excluded.published >= published AND
                    (excluded.received > received OR (?8 AND excluded.received = received))",
            )?;
            let mut get = tx.prepare_cached(
                "SELECT id,search<>?4,title<>?5 OR published<>?6
                 FROM story WHERE owner=?1 AND source=?2 AND external=?3",
            )?;
            let mut index = tx.prepare_cached(
                "INSERT OR REPLACE INTO terms(rowid,entry)
                 SELECT id,entry FROM searchable WHERE id=?1",
            )?;
            let mut associate = tx.prepare_cached(
                "INSERT OR IGNORE INTO subject (story, topic, ticker, folded) VALUES (?1,?2,?3,?4)",
            )?;
            for story in stories {
                // A port may assemble a Story itself. Keep invalid values out
                // here so that an oversized row cannot poison a later page.
                if !StoryId::valid_id(&story.key.id)
                    || !valid_title(&story.title)
                    || story.published.is_some_and(|t| !valid_time(t))
                    || !story.topics.iter().all(Topic::valid)
                {
                    return Err(Error::InvalidQuery);
                }
                let source = story.key.source.key();
                let search = format!("{} {}", story.key.source.label(), story.title).to_lowercase();
                let existing: Option<(i64, bool, bool)> = get
                    .query_row(
                        params![
                            self.owner,
                            source,
                            &*story.key.id,
                            search,
                            story.title,
                            story.published.unwrap_or(0)
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let accepted = insert.execute(params![
                    self.owner,
                    source,
                    &*story.key.id,
                    story.published.unwrap_or(0),
                    story.title,
                    search,
                    received,
                    replace_ties
                ])? == 1;
                let (row, title_changed, different) =
                    existing.unwrap_or_else(|| (tx.last_insert_rowid(), true, true));
                let mut revised = accepted && different;
                // Receipt order decides which title and article win. A late
                // history page can still supply a missing publisher time.
                if !accepted && let Some(at) = story.published {
                    revised |= tx.execute(
                        "UPDATE story SET published=? WHERE id=? AND published=0",
                        params![at, row],
                    )? != 0;
                }
                // A replay can carry a new ticker without a newer title.
                // Avoid rewriting the index on ordinary repeated deliveries.
                let mut reindex = accepted && title_changed;
                for topic in &story.topics {
                    let ticker = topic.ticker();
                    let inserted = associate.execute(params![
                        row,
                        topic.key(),
                        ticker,
                        ticker.map(str::to_lowercase)
                    ])?;
                    revised |= inserted != 0;
                    reindex |= inserted != 0 && topic.ticker().is_some();
                }
                if reindex {
                    index.execute([row])?;
                }
                if let Some(article) = &story.article
                    && accepted
                {
                    revised |= save_article(&tx, row, article)?;
                }
                if existing.is_none() {
                    edits.added = true;
                } else if revised {
                    edits.revised.push(row);
                }
            }
        }
        tx.commit()?;
        Ok(edits)
    }

    pub fn set_read(&self, key: &StoryId, read: bool) -> Result<bool> {
        self.db
            .execute(
                "UPDATE story SET read=? WHERE owner=? AND source=? AND external=?",
                params![read, self.owner, key.source.key(), &*key.id],
            )
            .map(|n| n == 1)
    }

    fn row(&self, key: &StoryId) -> Result<i64> {
        self.db.query_row(
            "SELECT rowid FROM story WHERE owner=? AND source=? AND external=?",
            params![self.owner, key.source.key(), &*key.id],
            |r| r.get(0),
        )
    }

    pub fn save_article(&self, key: &StoryId, article: &Article) -> Result<()> {
        save_article(&self.db, self.row(key)?, article).map(|_| ())
    }

    pub fn article(&self, key: &StoryId) -> Result<Option<Article>> {
        self.db
            .query_row(
                "SELECT text,link FROM body WHERE story=?",
                [self.row(key)?],
                |r| {
                    let text: String = r.get(0)?;
                    if !valid_body(&text) {
                        return Err(Error::InvalidQuery);
                    }
                    Ok(Article {
                        text: text.into(),
                        link: r
                            .get::<_, Option<String>>(1)?
                            .as_deref()
                            .and_then(Link::parse),
                    })
                },
            )
            .optional()
    }

    fn subjects(&self) -> Result<rusqlite::CachedStatement<'_>> {
        self.db
            .prepare_cached("SELECT topic,ticker FROM subject WHERE story=?1 ORDER BY topic")
    }

    /// A reader can be on an older page or missing from an unread-only list.
    /// Look up its stable identity without relaxing the list's filters.
    pub(crate) fn headline(&self, key: &StoryId, symbols: Option<&[Symbol]>) -> Result<Headline> {
        let mut subjects = self.subjects()?;
        self.db
            .prepare_cached(
                "SELECT s.rowid,s.source,s.external,s.published,s.title,s.read,b.link
             FROM story s LEFT JOIN body b ON b.story=s.rowid
             WHERE owner=?1 AND source=?2 AND external=?3",
            )?
            .query_row(params![self.owner, key.source.key(), &*key.id], |r| {
                headline(r, &mut subjects, &selection(symbols))
            })
    }

    // A rare term can be found without visiting every headline. For a
    // common one, the timeline finds a page sooner than sorting every hit.
    fn indexed(&self, needle: &str) -> Result<Option<String>> {
        if needle.chars().nth(2).is_none() || !plain(needle, false) {
            return Ok(None);
        }
        // The entire input is one literal phrase, including embedded quotes.
        let phrase = format!("\"{}\"", needle.replace('"', "\"\""));
        let common: bool = self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM terms WHERE terms MATCH ?1 LIMIT 1 OFFSET ?2)",
            )?
            .query_row(params![phrase, MAX_HEADLINES as i64 * 2], |r| r.get(0))?;
        Ok((!common).then_some(phrase))
    }

    /// Keyset pagination. New headlines arriving above the window do not shift
    /// an older page. SQLite filters the whole archive before cutting the page.
    pub fn page(&self, filter: &Filter<'_>, seek: Seek, limit: usize) -> Result<Page> {
        if filter.sources.is_empty() || filter.symbols.is_some_and(<[_]>::is_empty) || limit == 0 {
            return Ok(Page::default());
        }
        let limit = limit.min(MAX_HEADLINES);
        let sources = encode(filter.sources.iter().map(Source::key))?;
        let selected = selection(filter.symbols);
        if filter.symbols.is_some() && selected.is_empty() {
            // Markets no feed has a name for, a coin for one. Not "everything".
            return Ok(Page::default());
        }
        let topics = serde_json::to_string(&selected).map_err(|_| Error::InvalidQuery)?;
        // One busy contract can fill the archive. Probe a bounded number
        // of associations before deciding whether to sort just those hits
        // or to read already ordered stories from the timeline.
        let focused = !selected.is_empty()
            && !self
                .db
                .prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM subject WHERE topic IN
                   (SELECT value FROM json_each(?1)) LIMIT 1 OFFSET ?2)",
                )?
                .query_row(params![topics, MAX_HEADLINES as i64 * 2], |r| {
                    r.get::<_, bool>(0)
                })?;
        let (from, condition) = if selected.is_empty() {
            ("story s", "1")
        } else if focused {
            (
                "(SELECT DISTINCT story FROM subject WHERE topic IN
                        (SELECT value FROM json_each(?6))) hit
                        CROSS JOIN story s ON s.id=hit.story",
                "1",
            )
        } else {
            // Unary + keeps SQLite from probing each possible topic per story.
            (
                "story s",
                "EXISTS (SELECT 1 FROM subject WHERE story=s.id
                        AND +topic IN (SELECT value FROM json_each(?6)))",
            )
        };
        let needle = filter
            .search
            .trim()
            .chars()
            .take(MAX_SEARCH)
            .collect::<String>()
            .to_lowercase();
        // A focused page visits very few rows. In a broad search collect
        // ticker hits once rather than traversing the index per headline.
        let ticker = if focused {
            "EXISTS (SELECT 1 FROM subject WHERE story=s.rowid AND instr(folded,?7)>0)"
        } else {
            "s.rowid IN (SELECT story FROM subject WHERE instr(folded,?7)>0)"
        };
        let labels = if !needle.is_empty() && filter.sources.contains(&Source::Sec) {
            let names = filter
                .labels
                .into_iter()
                .flat_map(Context::listings)
                .chain(filter.symbols.unwrap_or_default())
                .filter_map(|listing| Some((listing.cik?, &listing.ticker)))
                .filter(|(_, ticker)| ticker.to_lowercase().contains(&needle))
                .map(|(cik, _)| Topic::Cik(cik).key());
            Some(encode(names)?)
        } else {
            None
        };
        let (cursor, op, order) = match seek {
            Seek::Latest => (
                Cursor {
                    published: Some(i64::MAX),
                    row: i64::MAX,
                },
                "<",
                "DESC",
            ),
            Seek::Older(c) => (c, "<", "DESC"),
            Seek::Newer(c) => (c, ">", "ASC"),
        };
        // A sparse selection starts at the subject index. A broader
        // request can start at the text hits, plus SEC aliases resolved
        // from the local listings. Owner and filter checks apply to both.
        let (from, matching, needle) = if !focused && let Some(phrase) = self.indexed(&needle)? {
            (
                "(SELECT rowid AS story FROM terms WHERE terms MATCH ?7
                  UNION SELECT story FROM subject WHERE topic IN
                       (SELECT value FROM json_each(?9))) hit
                  CROSS JOIN story s ON s.id=hit.story",
                "1".to_owned(),
                phrase,
            )
        } else {
            (
                from,
                format!(
                    "(?7='' OR instr(search,?7)>0 OR {ticker}
                OR (?9 IS NOT NULL AND s.rowid IN (SELECT story FROM subject
                    WHERE topic IN (SELECT value FROM json_each(?9)))))"
                ),
                needle,
            )
        };
        let mut query = self.db.prepare_cached(&format!(
            "SELECT s.rowid,s.source,s.external,s.published,s.title,s.read,b.link
             FROM {from} LEFT JOIN body b ON b.story=s.rowid
             WHERE owner=?1 AND (published,s.rowid) {op} (?2,?3)
             AND source IN (SELECT value FROM json_each(?4))
             AND (NOT ?5 OR read=0)
             AND {condition}
             AND {matching}
             ORDER BY published {order},s.rowid {order} LIMIT ?8"
        ))?;
        let mut subjects = self.subjects()?;
        let mut found = query.query(params![
            self.owner,
            cursor.published.unwrap_or(0),
            cursor.row,
            sources,
            filter.unread,
            topics,
            needle,
            limit as i64 + 1,
            labels
        ])?;
        let mut rows = Vec::new();
        let mut more = false;
        while let Some(r) = found.next()? {
            if rows.len() == limit {
                more = true;
                break;
            }
            rows.push(headline(r, &mut subjects, &selected)?);
        }
        let (has_newer, has_older) = match seek {
            Seek::Newer(_) => {
                rows.reverse();
                (more, true)
            }
            Seek::Older(_) => (true, more),
            Seek::Latest => (false, more),
        };
        Ok(Page {
            seek,
            rows: rows.into(),
            has_newer,
            has_older,
        })
    }
}

// SQLite's lower() only changes ASCII. Use the same Unicode conversion as
// headlines and queries, keeping the original ticker for the reader. Earlier
// private archives have no folded column and version 2 indexed ASCII alone.
fn install_search(db: &Connection, version: i64) -> Result<()> {
    if version == 2 {
        db.execute_batch("DROP VIEW searchable; DROP TABLE terms;")?;
    }
    db.execute_batch("ALTER TABLE subject ADD COLUMN folded TEXT;")?;
    if version > 0 {
        let mut read = db.prepare(
            "SELECT story,topic,ticker FROM subject
             WHERE (story,topic)>(?1,?2) AND ticker IS NOT NULL
             ORDER BY story,topic LIMIT ?3",
        )?;
        let mut write = db.prepare("UPDATE subject SET folded=?3 WHERE story=?1 AND topic=?2")?;
        let mut after = (0_i64, String::new());
        loop {
            let page = read
                .query_map(params![after.0, after.1, MAX_HEADLINES as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>>>()?;
            if page.is_empty() {
                break;
            }
            for (story, topic, ticker) in page {
                write.execute(params![story, topic, ticker.to_lowercase()])?;
                after = (story, topic);
            }
        }
    }
    db.execute_batch(include_str!("search.sql"))
}

fn selection(symbols: Option<&[Symbol]>) -> HashSet<String> {
    symbols
        .unwrap_or_default()
        .iter()
        .flat_map(Symbol::topics)
        .map(|t| t.key())
        .collect()
}

fn headline(
    r: &rusqlite::Row<'_>,
    subjects: &mut rusqlite::Statement<'_>,
    selected: &HashSet<String>,
) -> Result<Headline> {
    let row = r.get(0)?;
    let source = Source::parse(&r.get::<_, String>(1)?).ok_or(Error::InvalidQuery)?;
    let key = StoryId::new(source, &r.get::<_, String>(2)?).ok_or(Error::InvalidQuery)?;
    let time = r.get::<_, i64>(3)?;
    let title = r.get::<_, String>(4)?;
    if !valid_title(&title) || (time != 0 && !valid_time(time)) {
        return Err(Error::InvalidQuery);
    }
    // Prefer the contracts that qualified this row, even if the same
    // item has arrived for many more contracts than fit on screen.
    let mut related = subjects.query([row])?;
    let mut tags = Vec::new();
    let mut others = Vec::new();
    while tags.len() < MAX_TAGS
        && let Some(tag) = related.next()?
    {
        let name: String = tag.get(0)?;
        if selected.is_empty() || selected.contains(&name) {
            tags.push(topic(&name, tag.get(1)?)?);
        } else if others.len() < MAX_TAGS {
            others.push(topic(&name, tag.get(1)?)?);
        }
    }
    tags.extend(others.into_iter().take(MAX_TAGS - tags.len()));
    Ok(Headline {
        key,
        cursor: Cursor {
            published: (time != 0).then_some(time),
            row,
        },
        title: title.into(),
        topics: tags.into(),
        read: r.get(5)?,
        link: r
            .get::<_, Option<String>>(6)?
            .as_deref()
            .and_then(Link::parse),
    })
}

fn valid_title(title: &str) -> bool {
    !title.trim().is_empty() && title.len() <= MAX_TITLE && plain(title, false)
}

fn valid_body(text: &str) -> bool {
    text.len() <= MAX_BODY && plain(text, true)
}

fn save_article(db: &Connection, row: i64, article: &Article) -> Result<bool> {
    if !valid_body(&article.text) {
        return Err(Error::InvalidQuery);
    }
    db.execute(
        "INSERT INTO body(story,text,link) VALUES (?,?,?)
        ON CONFLICT(story) DO UPDATE SET
            text=coalesce(nullif(excluded.text,''),text),
            link=coalesce(excluded.link,link)
        WHERE (excluded.text<>'' AND excluded.text<>text)
            OR (excluded.link IS NOT NULL AND excluded.link IS NOT link)",
        params![row, &*article.text, article.link.as_ref().map(Link::as_str)],
    )
    .map(|n| n != 0)
}

fn encode(items: impl Iterator<Item = String>) -> Result<String> {
    serde_json::to_string(&items.collect::<Vec<_>>()).map_err(|_| Error::InvalidQuery)
}

fn topic(key: &str, ticker: Option<String>) -> Result<Topic> {
    let bad = || Error::InvalidQuery;
    let (kind, value) = key.split_once(':').ok_or_else(bad)?;
    let ticker = || {
        ticker
            .filter(|s| valid_ticker(s))
            .map(Into::into)
            .ok_or_else(bad)
    };
    let topic = match kind {
        "us" => Topic::Us(ticker()?),
        "ib" => Topic::Contract(value.parse().map_err(|_| bad())?, ticker()?),
        "sec" => Topic::Cik(value.parse().map_err(|_| bad())?),
        _ => return Err(bad()),
    };
    if !topic.valid() || topic.key() != key {
        return Err(bad());
    }
    Ok(topic)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::TestArchive;

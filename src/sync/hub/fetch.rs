//! Read one complete snapshot. Offering a cursor is not an acknowledgement.
//! Only the next request bearing the saved cursor allows us to forget marks.

use super::{Client, Connection, Fault, Id, KEEP_MS, Result, Row, Tag, params, policy, random};

/// A phone that saved the exact records in a committed batch need not
/// download them again. A changed row, including a change at the same
/// sequence after a restore, cannot match both the sequence and nonce.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Installed {
    first: Tag,
    count: usize,
}

impl Installed {
    fn contains(&self, tag: Tag) -> bool {
        tag.nonce == self.first.nonce
            && tag.seq >= self.first.seq
            && (tag.seq - self.first.seq) < self.count as i64
    }
}

#[derive(serde::Serialize)]
pub(crate) struct Listing {
    /// Stable even across restarts. A phone must review a replacement
    /// workspace on the same computer before sending any local edits.
    pub workspace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<super::PhoneFormat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sharing: Option<Vec<&'static str>>,
    pub turn: Id,
    pub full: bool,
    pub review: bool,
    pub used: usize,
    pub(in crate::sync) rows: Vec<Row>,
    // On the link the cursor comes last, after every record.
    pub cursor: Tag,
}

pub(super) struct Position {
    accepted: Option<Tag>,
    offered: Option<Tag>,
    pub(super) turn: Id,
    seen: i64,
    review: bool,
    head: i64,
    floor: i64,
}

impl Position {
    fn aged(&self, now: i64) -> bool {
        now.saturating_sub(self.seen) >= KEEP_MS
    }

    fn behind(&self) -> bool {
        self.accepted
            .or(self.offered)
            .is_some_and(|t| t.seq < self.floor)
    }

    pub(super) fn needs_review(&self, now: i64) -> bool {
        self.review || self.aged(now) || self.behind()
    }

    pub(super) fn can_push(&self, now: i64) -> bool {
        self.accepted.is_some() && !self.needs_review(now)
    }
}

fn tag(bytes: Option<Vec<u8>>) -> Result<Option<Tag>> {
    bytes
        .map(|b| Tag::read(&b).ok_or(Fault::Storage))
        .transpose()
}

impl Client {
    pub(super) fn position(&self, db: &Connection) -> Result<Position> {
        let (accepted, offered, turn, seen, review, head, floor) = db
            .prepare_cached(
                "SELECT accepted,offered,turn,seen,review,head,floor
             FROM hub_peer,hub_state WHERE device=?1 AND id=1",
            )?
            .query_row([&self.device], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?;
        Ok(Position {
            accepted: tag(accepted)?,
            offered: tag(offered)?,
            turn,
            seen,
            review,
            head,
            floor,
        })
    }

    /// The caller has applied the whole listing and committed its checkpoint.
    /// A cursor from another device, a future position or a rollback proves nothing.
    pub fn acknowledge(&self, cursor: Tag) -> Result<()> {
        self.transaction(|db, now| {
            compact(db, now)?;
            let pos = self.position(db)?;
            if pos.accepted == Some(cursor) {
                return Ok(());
            }
            if pos.offered != Some(cursor) || cursor.seq > pos.head {
                return Err(Fault::Restored);
            }
            // A late acknowledgement cannot stand in for reviewing changes
            // made since the last time the device was here.
            if cursor.seq < pos.floor || pos.aged(now) || !pos.review && pos.behind() {
                return Err(Fault::Review);
            }
            db.execute(
                "UPDATE hub_peer SET accepted=offered, offered=NULL, ack=?1,
                     seen=?2, review=0 WHERE device=?3",
                params![cursor.seq, now, self.device],
            )?;
            compact(db, now)
        })
    }

    pub fn fetch(&self, since: Option<Tag>) -> Result<Listing> {
        self.fetch_delta(since, None)
    }

    pub(super) fn fetch_delta(
        &self,
        since: Option<Tag>,
        installed: Option<Installed>,
    ) -> Result<Listing> {
        if installed.as_ref().is_some_and(|range| {
            range.first.seq <= 0 || !(1..=super::PUSH_ITEMS).contains(&range.count)
        }) {
            return Err(Fault::Invalid);
        }
        self.transaction(|db, now| {
            compact(db, now)?;
            let pos = self.position(db)?;
            if since.is_some_and(|t| !(0..=pos.head).contains(&t.seq)) {
                return Err(Fault::Restored);
            }
            // Another offer can overtake the last checkpoint saved on the
            // device, e.g. when the reply to a full review is lost. Don't
            // trust an unknown checkpoint for a delta or an acknowledgement.
            let unknown = since.is_some() && since != pos.accepted && since != pos.offered;
            let expired = pos.needs_review(now) || unknown;
            let new_review = expired && (!pos.review || pos.aged(now));
            let full = since.is_none() || expired;
            let start = if full { 0 } else { since.map_or(0, |t| t.seq) };
            let previous = pos.offered.or(pos.accepted);
            let mut saw_mark = false;
            let mut rows = Vec::new();
            if pos.head > start {
                let sql = format!(
                    "SELECT {} FROM hub_record WHERE seq>?1 ORDER BY seq",
                    Row::COLUMNS
                );
                let mut select = db.prepare_cached(&sql)?;
                for row in select.query_map([start], Row::read)? {
                    let row = row?;
                    let name = policy::name(&row.name)?;
                    if row.tag.seq > pos.head {
                        return Err(Fault::Storage);
                    }
                    saw_mark |= row.value.is_none() && row.tag.seq > previous.map_or(0, |t| t.seq);
                    // Complete listings rebuild the cache, including after
                    // category changes. Never omit a row from such a listing.
                    if !full
                        && installed
                            .as_ref()
                            .is_some_and(|range| range.contains(row.tag))
                    {
                        continue;
                    }
                    if self.permits(&name)
                        && let Some(row) = self.readable(row, &name)?
                    {
                        rows.push(row);
                    }
                }
            }
            // An old create without a tag looks like a fresh one after the
            // deletion is collected. Invalidate it before offering the cursor
            // whose acknowledgement could release that mark.
            let turn = if new_review || saw_mark {
                random()?
            } else {
                pos.turn
            };
            let known = previous.filter(|t| t.seq == pos.head);
            let cursor = match known {
                Some(known) if !new_review => known,
                _ => Tag {
                    seq: pos.head,
                    nonce: random()?,
                },
            };
            if Some(cursor) != known || expired != pos.review {
                db.execute(
                    "UPDATE hub_peer SET offered=?1, review=?2, turn=?3, seen=?4 WHERE device=?5",
                    params![cursor.bytes(), expired, turn, now, self.device],
                )?;
            } else if !expired && now.saturating_sub(pos.seen) >= 3_600_000 {
                db.execute(
                    "UPDATE hub_peer SET seen=?1 WHERE device=?2",
                    params![now, self.device],
                )?;
            }
            let used: i64 =
                db.query_row("SELECT used FROM hub_state WHERE id=1", [], |r| r.get(0))?;
            let used = usize::try_from(used).map_err(|_| Fault::Storage)?;
            Ok(Listing {
                workspace: self.workspace().to_owned(),
                format: self.format,
                sharing: self
                    .sharing
                    .as_ref()
                    .map(|allowed| allowed.iter().map(|c| c.key()).collect()),
                cursor,
                turn,
                full,
                review: expired,
                used,
                rows,
            })
        })
    }
}

/// The floor survives the last tombstone. An old checkpoint below it always
/// needs a full listing, even after a clock correction or a restored client.
pub(super) fn compact(db: &Connection, now: i64) -> Result<()> {
    let through: i64 = db
        .prepare_cached("SELECT coalesce(min(ack),(SELECT head FROM hub_state)) FROM hub_peer")?
        .query_row([], |r| r.get(0))?;
    // A cutoff before the clock's range cannot match any deletion.
    let cutoff = now.checked_sub(KEEP_MS);
    for (clause, limit) in [("seq<=?1", Some(through)), ("deleted<=?1", cutoff)] {
        let filter = format!("FROM hub_record WHERE deleted IS NOT NULL AND {clause}");
        let (highest, bytes): (Option<i64>, Option<i64>) = db
            .prepare_cached(&format!("SELECT max(seq),sum(size) {filter}"))?
            .query_row([limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if let (Some(highest), Some(bytes)) = (highest, bytes) {
            db.prepare_cached(&format!("DELETE {filter}"))?
                .execute([limit])?;
            db.execute(
                "UPDATE hub_state SET floor=max(floor,?1),used=used-?2 WHERE id=1",
                params![highest, bytes],
            )?;
        }
    }
    Ok(())
}

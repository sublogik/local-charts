//! News on the existing read-only market connection and its shared limiter.
//! See ibapi 6.2 docs/wire-facts/news.md, especially "Historical news range".
use super::{Kind, Link, Request, Stamp, TwsGateway, pacing, wire_error};
use crate::model::news::{
    Article, Code, Provider, Source, Story, StoryId, Topic, clean, valid_time,
};
use crate::service::news::{Batch, Failure, History, Ibkr, Tape};
use crate::service::work_queue::Urgency;
use ibapi::client::blocking::{Client, Subscription};
use ibapi::news::{ArticleType, HistoricalNewsPage, NewsArticleBody, NewsHeadline, NewsProvider};
use ibapi::subscriptions::{Gap, SubscriptionItem};
use local_charts_market::ports::gateway::Error;
use local_charts_market_core::{Timeframe, lock::lock};
use std::sync::Arc;
use time::OffsetDateTime;

const LIMIT: u16 = 300;

#[derive(Clone)]
struct Session {
    gateway: Arc<TwsGateway>,
    client: Arc<Client>,
    stamp: Stamp,
    generation: u64,
    providers: Arc<[Provider]>,
    accounts: Arc<[String]>,
}

pub(in crate::service) fn connect(
    gateway: Arc<TwsGateway>,
    generation: u64,
) -> Result<Arc<dyn Ibkr>, Failure> {
    // A request for this login must not make a new connection, try another
    // port or silently follow a reconnected client into another session.
    let (client, stamp) = {
        let link = lock(&gateway.link);
        let Some(Link::Up { client, stamp, .. }) = link.as_ref() else {
            return Err(Failure::Lost);
        };
        (client.clone(), *stamp)
    };
    let mut session = Session {
        accounts: client.handshake_managed_accounts().into(),
        client,
        stamp,
        generation,
        gateway,
        providers: Arc::default(),
    };
    session.providers = providers(session.ask(Kind::Lookup, Client::news_providers)?.0);
    Ok(Arc::new(session))
}

fn providers(rows: Vec<NewsProvider>) -> Arc<[Provider]> {
    let mut result = Vec::new();
    for row in rows {
        if let Some(code) = Code::new(&row.code) {
            let source = Source::Ibkr(code);
            if !result.iter().any(|p: &Provider| p.source == source) {
                result.push(Provider {
                    source,
                    name: clean(&row.name, 96).into(),
                });
            }
        }
    }
    result.into()
}

fn failure(error: Error) -> Failure {
    match error {
        Error::Refused { code, .. } => Failure::Refused(code),
        Error::Malformed(_) => Failure::Malformed,
        Error::TimedOut => Failure::Unavailable,
        _ => Failure::Lost,
    }
}

impl Session {
    fn allows(&self, code: &Code) -> bool {
        self.providers
            .iter()
            .any(|p| matches!(&p.source, Source::Ibkr(c) if c == code))
    }

    fn check(&self) -> Result<(), Failure> {
        if self.current() {
            Ok(())
        } else {
            Err(Failure::Lost)
        }
    }

    fn error(&self, err: ibapi::Error) -> Failure {
        failure(self.gateway.meter.record(wire_error(err, String::new)))
    }

    fn ask<T>(
        &self,
        kind: Kind,
        send: impl FnOnce(&Client) -> Result<T, ibapi::Error>,
    ) -> Result<(T, Request), Failure> {
        self.gateway.meter.check(kind).map_err(failure)?;
        self.check()?;
        let count = self.gateway.meter.begin(kind);
        let value = send(&self.client).map_err(|e| self.error(e))?;
        self.check()?;
        Ok((value, count))
    }
}

impl Ibkr for Session {
    fn providers(&self) -> &[Provider] {
        &self.providers
    }

    fn current(&self) -> bool {
        let gateway = &self.gateway;
        let configured = gateway.wanted();
        let link = lock(&gateway.link);
        matches!(link.as_ref(), Some(Link::Up { client, wanted, .. }) if
            gateway.generation() == self.generation && wanted == &configured
            && Arc::ptr_eq(client, &self.client) && client.is_connected()
            && !self.stamp.lost && Stamp::read(client) == self.stamp)
    }

    fn history(&self, request: History<'_>) -> Result<Batch, Failure> {
        if request.symbol.conid <= 0
            || request.before.is_some_and(|ms| !valid_time(ms))
            || request.codes.is_empty()
            || !request.codes.iter().all(|code| self.allows(code))
        {
            return Err(Failure::Unavailable);
        }
        let codes: Vec<_> = request.codes.iter().map(Code::as_str).collect();
        let before = request
            .before
            .map(|ms| OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)))
            .transpose()
            .map_err(|_| Failure::Malformed)?;
        let meter = &self.gateway.meter;
        meter.check(Kind::History).map_err(failure)?;
        // One queue shared with the charts. A distinct key keeps a news
        // request from being mistaken for a duplicate candle window.
        let ticker = format!("news:{}", request.symbol.conid);
        let _slot = meter
            .pace
            .wait(
                pacing::Ask {
                    ticker: &ticker,
                    length: Timeframe::MINUTE_1,
                    end: request.before,
                    limit: pacing::open_limit(self.gateway.wanted().reserved_lines()),
                },
                || Urgency::Background,
                || {
                    (self.current() && (request.wanted)())
                        .then_some(())
                        .ok_or(Error::Disconnected)
                },
            )
            .map_err(failure)?;
        if !(request.wanted)() {
            return Err(Failure::Unavailable);
        }
        let (page, _) = self.ask(Kind::History, |client| {
            let page = client
                .historical_news(request.symbol.conid, &codes)
                .limit(LIMIT);
            match before {
                Some(at) => page.before(at).page(),
                None => page.page(),
            }
        })?;
        Ok(history(page, request))
    }

    fn broad_tape(&self, code: &Code) -> Result<Box<dyn Tape>, Failure> {
        if !self.allows(code) {
            return Err(Failure::Unavailable);
        }
        let (stream, count) = self.ask(Kind::Quote, |c| c.broad_tape_news(code.as_str()))?;
        Ok(Box::new(BroadTape {
            stream,
            code: code.clone(),
            session: self.clone(),
            _count: count,
        }))
    }

    fn conid(&self, ticker: &str) -> Result<Option<i32>, Failure> {
        self.gateway.meter.check(Kind::Lookup).map_err(failure)?;
        self.check()?;
        let number = self.gateway.conid(ticker);
        self.check()?;
        Ok(number)
    }

    fn accounts(&self) -> &[String] {
        &self.accounts
    }

    fn article(&self, key: &StoryId) -> Result<Article, Failure> {
        let Source::Ibkr(code) = &key.source else {
            return Err(Failure::Unavailable);
        };
        if !self.allows(code) || !StoryId::valid_id(&key.id) {
            return Err(Failure::Unavailable);
        }
        let (body, _) = self.ask(Kind::Lookup, |c| c.news_article(code.as_str(), &key.id))?;
        Ok(article(body))
    }
}

struct BroadTape {
    stream: Subscription<NewsHeadline>,
    code: Code,
    session: Session,
    _count: Request,
}

impl Tape for BroadTape {
    fn next(&mut self) -> Result<Option<Story>, Failure> {
        self.session.check()?;
        while let Some(frame) = self.stream.try_next() {
            match frame.map_err(|e| self.session.error(e))? {
                SubscriptionItem::Gap(Gap::Reconnected) => return Err(Failure::Lost),
                SubscriptionItem::Gap(_) => return Err(Failure::Incomplete),
                SubscriptionItem::Notice(note) if note.is_error() => {
                    return Err(failure(
                        self.session.gateway.meter.refused(note.code, note.message),
                    ));
                }
                SubscriptionItem::Notice(_) => continue,
                SubscriptionItem::Data(row) => {
                    self.session.check()?;
                    return tape_headline(row, &self.code).map(Some);
                }
            }
        }
        if self.stream.is_terminated() {
            self.session.check()?;
            Err(Failure::Unavailable)
        } else {
            Ok(None)
        }
    }
}

fn headline(row: NewsHeadline, allowed: &[Code]) -> Option<Story> {
    let code = Code::new(&row.provider_code)?;
    if !allowed.contains(&code) {
        return None;
    }
    let key = StoryId::new(Source::Ibkr(code), &row.article_id)?;
    let at = row
        .time
        .and_then(|time| i64::try_from(time.unix_timestamp_nanos() / 1_000_000).ok());
    let title = row
        .headline
        .strip_prefix("{A:")
        .and_then(|s| s.split_once('}'))
        .map_or(row.headline.as_str(), |(_, s)| s);
    Story::new(key, at, title)
}

fn tape_headline(row: NewsHeadline, code: &Code) -> Result<Story, Failure> {
    // This frame has already been consumed. Keep any following valid frames.
    headline(row, std::slice::from_ref(code)).ok_or(Failure::Incomplete)
}

fn history(page: HistoricalNewsPage, request: History<'_>) -> Batch {
    let mut stories = Vec::new();
    let mut incomplete = page.headlines.len() > usize::from(LIMIT);
    for raw in page.headlines.into_iter().take(usize::from(LIMIT)) {
        let Some(mut row) = headline(raw, request.codes) else {
            incomplete = true;
            continue;
        };
        if let (Some(before), Some(at)) = (request.before, row.published)
            && at >= before
        {
            incomplete = true;
            continue;
        }
        row.topics.push(Topic::Contract(
            request.symbol.conid,
            request.symbol.ticker.clone(),
        ));
        stories.push(row);
    }
    let oldest = stories.iter().filter_map(|s| s.published).min();
    // The wire format is whole seconds. Overlap the last second, then move
    // strictly back (and report the gap) if 300 items share one timestamp.
    let next = if page.has_more {
        let overlap = oldest.map(|at| at / 1000 * 1000 + 1000);
        if overlap.is_none() || request.before.is_some_and(|b| overlap >= Some(b)) {
            incomplete = true;
            oldest
                .map(|at| at / 1000 * 1000)
                .filter(|at| valid_time(*at))
        } else {
            overlap
        }
    } else {
        None
    };
    Batch {
        stories,
        next,
        incomplete,
    }
}

fn article(body: NewsArticleBody) -> Article {
    match body.article_type {
        ArticleType::Text => Article::from_text(&body.article_text, None),
        ArticleType::Binary | ArticleType::Unknown(_) => Article::default(),
    }
}

#[cfg(test)]
mod tests;

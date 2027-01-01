//! One phone's connection, from the moment it is a WebSocket to its end.
//!
//! It is one task that both reads and writes. Nothing waits in a queue for a phone: what it has not been
//! sent is found by comparing the revision it was last sent with the series, so a slow one costs no
//! memory and gets the newest state when it is ready.

use super::desk::series::{Feed, Key};
use super::desk::{Answer, Interest};
use super::roster::{Close, Seat};
use super::wire::pc::{Code, FeedState, Limits, ToPhone};
use super::wire::phone::{FromPhone, Have, Subscribe, Unread, read};
use super::wire::{MAX_MESSAGE, MAX_SUBS, VERSION};
use super::{Hub, workspace};
use crate::http_server::TokenBucket;
use futures_util::{SinkExt as _, StreamExt as _};
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Bytes, Error, Message};
use tokio_util::sync::CancellationToken;

/// Batches of updates a phone may not have confirmed before it is sent no more.
const UNCONFIRMED: u64 = 4;
/// Messages a phone may send at once, and then in a second.
const BURST: u32 = 30;
const PER_SECOND: f64 = 10.0;
/// Pages of history in a minute.
const PAGES: u32 = 12;
/// Charts a phone may open at once that ask the program for something new, and then in a minute.
const NEW_CHARTS: u32 = 16;
const NEW_CHARTS_PER_MINUTE: f64 = 12.0;

/// What a phone may still ask of the program. It is the phone's and not its connection's: whoever
/// connects again gets no more.
struct Allowance {
    charts: TokenBucket,
    pages: TokenBucket,
    workspace: TokenBucket,
}

impl Default for Allowance {
    fn default() -> Self {
        Self {
            charts: TokenBucket::new(NEW_CHARTS, NEW_CHARTS_PER_MINUTE / 60.0),
            pages: TokenBucket::new(PAGES, f64::from(PAGES) / 60.0),
            workspace: TokenBucket::new(12, 2.0),
        }
    }
}

/// The [`Allowance`] of each phone, by its id.
#[derive(Default)]
pub(super) struct Allowances(Mutex<HashMap<String, Arc<Mutex<Allowance>>>>);

impl Allowances {
    #[cfg(test)]
    pub(super) fn exhaust_workspace(&self, phone: &str, now: Instant) {
        let allowance = self.of(phone);
        let mut held = lock(&allowance);
        while held.workspace.take(now).is_ok() {}
    }

    fn of(&self, phone: &str) -> Arc<Mutex<Allowance>> {
        let mut held = lock(&self.0);
        let now = Instant::now();
        // Forgetting one that is whole again changes nothing.
        held.retain(|_, allowance| {
            let whole = {
                let allowance = lock(allowance);
                allowance.charts.is_full(now)
                    && allowance.pages.is_full(now)
                    && allowance.workspace.is_full(now)
            };
            Arc::strong_count(allowance) > 1 || !whole
        });
        Arc::clone(held.entry(phone.to_owned()).or_default())
    }
}

/// How long things may take. A struct so tests need not wait.
#[derive(Clone, Copy, Debug)]
pub(super) struct Times {
    /// From the connection to `hello`.
    pub hello: Duration,
    /// Between two `status`.
    pub status: Duration,
    /// Between two pings of a connection with nothing to say.
    pub ping: Duration,
    /// Without a sign of the phone.
    pub silence: Duration,
    /// For one message to be taken.
    pub write: Duration,
    /// Between two updates of a chart.
    pub update: Duration,
    /// Between two `feed` that only say when the last data came.
    pub heard: Duration,
    /// For the last words.
    pub goodbye: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            hello: Duration::from_secs(5),
            status: Duration::from_secs(10),
            ping: Duration::from_secs(15),
            silence: Duration::from_secs(45),
            write: Duration::from_secs(20),
            update: Duration::from_millis(250),
            heard: Duration::from_secs(5),
            goodbye: Duration::from_millis(300),
        }
    }
}

/// How a connection ends.
enum End {
    /// With a code.
    Say(Close),
    /// The phone is gone, or said goodbye itself.
    Gone,
}

/// A chart of the phone.
struct Sub {
    key: Key,
    /// `None` until the phone may open another chart.
    interest: Option<Arc<Interest>>,
    opens_at: Instant,
    have: Option<Have>,
    /// The first answer goes out even when it has no candles.
    answered: bool,
    next_update: Instant,
    feed: Option<(Feed, Instant)>,
    /// The page it waits for.
    page: Option<u32>,
}

struct Connection<S> {
    hub: Arc<Hub>,
    socket: WebSocketStream<S>,
    seat: Seat,
    workspace: Option<workspace::Channel>,
    /// Fires when this computer leaves the network the connection came in on.
    left: CancellationToken,
    subs: HashMap<u32, Sub>,
    /// The highest number a chart had. A lower one was another's, whose messages may still be under way.
    highest: u32,
    /// Told of every change of a series the phone shows.
    changed: Arc<tokio::sync::Notify>,
    answers: super::desk::Answers,
    search: Option<u32>,
    messages: TokenBucket,
    allowance: Arc<Mutex<Allowance>>,
    /// The number in the last ping, and the last that came back.
    pinged: u64,
    confirmed: u64,
    heard_at: Instant,
}

/// Talks to the phone on `stream`, which has been let in as `phone`, until one of them ends it.
pub(super) async fn serve<S>(hub: Arc<Hub>, stream: S, phone: String, left: CancellationToken)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
        .read_buffer_size(MAX_MESSAGE * 2)
        .write_buffer_size(0);
    let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, Some(config)).await;
    let seat = match hub.roster.seat(&phone) {
        Ok(seat) => seat,
        Err(why) => return goodbye(&mut socket, why, hub.times.goodbye).await,
    };
    hub.redraw.notify();
    let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel();
    let now = Instant::now();
    let allowance = hub.allowances.of(&phone);
    let mut connection = Connection {
        hub,
        socket,
        seat,
        workspace: None,
        left,
        subs: HashMap::new(),
        highest: 0,
        changed: Arc::new(tokio::sync::Notify::new()),
        answers,
        search: None,
        messages: TokenBucket::new(BURST, PER_SECOND),
        allowance,
        pinged: 0,
        confirmed: 0,
        heard_at: now,
    };
    let end = match connection.welcome(phone).await {
        Ok(()) => connection.talk(&mut answered).await,
        Err(end) => end,
    };
    // Nothing is fetched for it from here on, however long the goodbye takes.
    connection.subs.clear();
    let redraw = connection.hub.redraw.clone();
    if let End::Say(why) = end {
        goodbye(&mut connection.socket, why, connection.hub.times.goodbye).await;
    }
    drop(connection);
    redraw.notify();
}

/// Says why and gives the phone a moment to read it: closing a socket with something still unread in
/// it can take back what was sent last.
async fn goodbye<S>(socket: &mut WebSocketStream<S>, why: Close, within: Duration)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let frame = CloseFrame {
        code: CloseCode::from(why as u16),
        reason: "".into(),
    };
    let _ = tokio::time::timeout(within, async {
        if socket.close(Some(frame)).await.is_err() {
            return;
        }
        let mut unread = [0; 1024];
        while matches!(socket.get_mut().read(&mut unread).await, Ok(read) if read > 0) {}
    })
    .await;
}

/// The next moment something is due.
fn sooner(at: Instant, other: Instant) -> Instant {
    at.min(other)
}

impl<S> Connection<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    async fn send(&mut self, message: &ToPhone) -> Result<(), End> {
        self.write(Message::text(message.to_text())).await
    }

    /// Asks for a sign that the phone has read this far.
    async fn ping(&mut self) -> Result<(), End> {
        self.pinged += 1;
        let number = Bytes::copy_from_slice(&self.pinged.to_be_bytes());
        self.write(Message::Ping(number)).await
    }

    fn unconfirmed(&self) -> u64 {
        self.pinged - self.confirmed
    }

    /// Whether `pong` answers a ping, the latest or one before it. That it answers those before too is
    /// RFC 6455's: a phone may answer only the last.
    fn confirms(&mut self, pong: &Bytes) -> bool {
        let number = <[u8; 8]>::try_from(pong.as_ref()).map(u64::from_be_bytes);
        let asked = number.is_ok_and(|number| number > self.confirmed && number <= self.pinged);
        if let (true, Ok(number)) = (asked, number) {
            self.confirmed = number;
        }
        asked
    }

    /// Sends, unless the connection is to end meanwhile or the phone does not take it.
    async fn write(&mut self, message: Message) -> Result<(), End> {
        let within = self.hub.times.write;
        tokio::select! {
            biased;
            why = closed(&mut self.seat) => Err(End::Say(why)),
            () = self.left.cancelled() => Err(End::Say(Close::LeftNetwork)),
            sent = tokio::time::timeout(within, self.socket.send(message)) => match sent {
                Ok(Ok(())) => Ok(()),
                Ok(Err(_)) => Err(End::Gone),
                Err(_) => Err(End::Say(Close::Slow)),
            },
        }
    }

    /// The next message of the phone, or `None` for a frame that carries none.
    fn heard(
        &mut self,
        frame: Option<Result<Message, Error>>,
    ) -> Result<Option<Result<FromPhone, Unread>>, End> {
        let now = Instant::now();
        self.heard_at = now;
        let message = match frame {
            None | Some(Ok(Message::Close(_))) => return Err(End::Gone),
            Some(Err(Error::Capacity(_) | Error::Utf8(_) | Error::Protocol(_))) => {
                return Err(End::Say(Close::Foreign));
            }
            Some(Err(_)) => return Err(End::Gone),
            // Any other pong is a message like the rest.
            Some(Ok(Message::Pong(number))) if self.confirms(&number) => return Ok(None),
            Some(Ok(message)) => message,
        };
        if let Message::Binary(data) = &message
            && let Some(channel) = &mut self.workspace
        {
            if channel.starting() && lock(&self.allowance).workspace.take(now).is_err() {
                return Err(End::Say(Close::Foreign));
            }
            channel.receive(data, now.into()).map_err(End::Say)?;
            return Ok(None);
        }
        if self.messages.take(now).is_err() {
            return Err(End::Say(Close::Foreign));
        }
        match message {
            Message::Text(text) => match read(&text) {
                Err(Unread::Foreign) => Err(End::Say(Close::Foreign)),
                read => Ok(Some(read)),
            },
            Message::Binary(_) => Err(End::Say(Close::Foreign)),
            _ => Ok(None),
        }
    }

    async fn welcome(&mut self, phone: String) -> Result<(), End> {
        let until = tokio::time::Instant::now() + self.hub.times.hello;
        let versions = loop {
            let frame = tokio::select! {
                biased;
                why = closed(&mut self.seat) => return Err(End::Say(why)),
                () = self.left.cancelled() => return Err(End::Say(Close::LeftNetwork)),
                frame = tokio::time::timeout_at(until, self.socket.next()) => frame,
            };
            let Ok(frame) = frame else {
                return Err(End::Say(Close::Foreign));
            };
            match self.heard(frame)? {
                None => {}
                Some(Ok(FromPhone::Hello { versions })) => break versions,
                Some(_) => return Err(End::Say(Close::Foreign)),
            }
        };
        // Preference is explicit. Old clients advertising [1,2] still get
        // charts only. [2,1] can use the same socket with an older PC.
        let version = if versions.first() == Some(&workspace::VERSION)
            && let Some(service) = self.hub.workspace.get()
        {
            self.workspace = Some(workspace::Channel::new(service.clone(), phone));
            workspace::VERSION
        } else if versions.contains(&VERSION) {
            VERSION
        } else {
            return Err(End::Say(Close::Version));
        };
        let (port, routes) = self.hub.routes.borrow().clone();
        self.send(&ToPhone::Welcome {
            v: version,
            now: self.hub.desk.now_ms(),
            limits: Limits::default(),
            port,
            routes,
        })
        .await
    }

    async fn talk(&mut self, answered: &mut tokio::sync::mpsc::UnboundedReceiver<Answer>) -> End {
        let mut status = self.hub.desk.status();
        let mut routes = self.hub.routes.subscribe();
        let times = self.hub.times;
        let mut status_at = Instant::now();
        let mut ping_at = Instant::now() + times.ping;
        loop {
            let now = Instant::now();
            if now.duration_since(self.heard_at) >= times.silence {
                return End::Gone;
            }
            if now >= status_at || status.has_changed().unwrap_or(false) {
                let held = *status.borrow_and_update();
                let message = ToPhone::Status {
                    gateway: held.gateway,
                    since: held.since,
                    now: self.hub.desk.now_ms(),
                };
                if let Err(end) = self.send(&message).await {
                    return end;
                }
                status_at = now + times.status;
            }
            if routes.has_changed().unwrap_or(false) {
                let (port, routes) = routes.borrow_and_update().clone();
                if let Err(end) = self.send(&ToPhone::Routes { port, routes }).await {
                    return end;
                }
            }
            if now >= ping_at {
                if let Err(end) = self.ping().await {
                    return end;
                }
                ping_at = now + times.ping;
            }
            let due = match self.bring_up_to_date().await {
                Ok(due) => due,
                Err(end) => return end,
            };
            let mut wake = sooner(status_at, sooner(ping_at, self.heard_at + times.silence));
            if let Some(due) = due {
                wake = sooner(wake, due);
            }
            let changed = Arc::clone(&self.changed);
            let step = tokio::select! {
                biased;
                why = closed(&mut self.seat) => Err(End::Say(why)),
                () = self.left.cancelled() => Err(End::Say(Close::LeftNetwork)),
                frame = self.socket.next() => match self.heard(frame) {
                    Ok(Some(message)) => self.answer(message).await,
                    Ok(None) => Ok(()),
                    Err(end) => Err(end),
                },
                Some(answer) = answered.recv() => self.pass_on(answer).await,
                reply = workspace::next(&mut self.workspace) => match reply {
                    Ok(bytes) => self.write(Message::Binary(bytes)).await,
                    Err(why) => Err(End::Say(why)),
                },
                () = changed.notified() => Ok(()),
                _ = status.changed() => { status_at = Instant::now(); Ok(()) }
                changed = routes.changed() => {
                    routes.mark_changed();
                    changed.map_err(|_| End::Say(Close::Leaving))
                }
                () = tokio::time::sleep_until(wake.into()) => Ok(()),
            };
            if let Err(end) = step {
                return end;
            }
        }
    }

    /// Sends what each chart has that the phone does not. Returns when to look again if something had
    /// to wait.
    async fn bring_up_to_date(&mut self) -> Result<Option<Instant>, End> {
        let times = self.hub.times;
        let mut again: Option<Instant> = None;
        let mut wait = |at: Instant| again = Some(again.map_or(at, |held| held.min(at)));
        let mut batch = false;
        let ids: Vec<u32> = self.subs.keys().copied().collect();
        for id in ids {
            let now = Instant::now();
            if let Some(later) = self.open(id, now).await? {
                wait(later);
                continue;
            }
            let unconfirmed = self.unconfirmed();
            let mut messages = Vec::new();
            if let Some(sub) = self.subs.get_mut(&id)
                && let Some(interest) = &sub.interest
            {
                let series = lock(&interest.series);
                let feed = series.feed();
                match sub.feed {
                    Some((sent, _)) if sent == feed => {}
                    Some((sent, at)) if !feed.differs(&sent) && now < at + times.heard => {
                        wait(at + times.heard);
                    }
                    _ => {
                        sub.feed = Some((feed, now));
                        messages.push(feed.message(id));
                    }
                }
                let behind =
                    !sub.answered || sub.have.as_ref().is_none_or(|have| !series.is_held(have));
                if behind && unconfirmed < UNCONFIRMED {
                    if now < sub.next_update {
                        wait(sub.next_update);
                    } else if let Some((message, have)) = series.since(id, sub.have.as_ref()) {
                        sub.have = Some(have);
                        sub.answered = true;
                        sub.next_update = now + times.update;
                        messages.push(message);
                        batch = true;
                    }
                }
            }
            for message in messages {
                self.send(&message).await?;
            }
        }
        if batch {
            // The pong says when the phone has read this far.
            self.ping().await?;
        }
        Ok(again)
    }

    /// Follows the chart `id` if it is not yet and the phone may open another. Returns when to try again
    /// otherwise, which the phone is told.
    async fn open(&mut self, id: u32, now: Instant) -> Result<Option<Instant>, End> {
        let Some(sub) = self.subs.get_mut(&id) else {
            return Ok(None);
        };
        if sub.interest.is_some() {
            return Ok(None);
        }
        if now < sub.opens_at {
            return Ok(Some(sub.opens_at));
        }
        let desk = &self.hub.desk;
        let allowed = desk.is_warm(&sub.key) || lock(&self.allowance).charts.take(now).is_ok();
        if allowed {
            let reader = Arc::clone(&self.changed);
            sub.interest = Some(desk.subscribe(sub.key.clone(), reader));
            return Ok(None);
        }
        let wait = Duration::from_secs_f64(60.0 / NEW_CHARTS_PER_MINUTE);
        sub.opens_at = now + wait;
        let feed = Feed {
            state: FeedState::Error,
            code: Some(Code::RateLimited),
            retry_ms: Some(wait.as_millis() as u64),
            ..Feed::default()
        };
        let opens_at = sub.opens_at;
        self.send(&feed.message(id)).await?;
        Ok(Some(opens_at))
    }

    /// Passes on the answer to a request that took a while, if it is still waited for.
    async fn pass_on(&mut self, answer: Answer) -> Result<(), End> {
        let awaited = if self.search == Some(answer.id) {
            self.search = None;
            true
        } else if let Some(sub) = self
            .subs
            .values_mut()
            .find(|sub| sub.page == Some(answer.id))
        {
            sub.page = None;
            true
        } else {
            false
        };
        if awaited {
            self.send(&answer.message).await?;
        }
        Ok(())
    }

    async fn answer(&mut self, message: Result<FromPhone, Unread>) -> Result<(), End> {
        let message = match message {
            Ok(message) => message,
            Err(Unread::Foreign) => return Err(End::Say(Close::Foreign)),
            Err(Unread::Answer(refusal)) => {
                // The chart that had this number was to be replaced.
                if let ToPhone::Feed { sub, .. } = *refusal {
                    self.subs.remove(&sub);
                    self.highest = self.highest.max(sub);
                }
                return self.send(&refusal).await;
            }
        };
        match message {
            // Said once; again it changes nothing.
            FromPhone::Hello { .. } => Ok(()),
            FromPhone::Ping { id } => {
                let now = self.hub.desk.now_ms();
                self.send(&ToPhone::Pong { id, now }).await
            }
            FromPhone::Unsubscribe { sub } => {
                self.subs.remove(&sub);
                Ok(())
            }
            FromPhone::Subscribe(wanted) => self.subscribe(wanted).await,
            FromPhone::History { id, sub, before } => {
                let now = Instant::now();
                let Some(chart) = self.subs.get_mut(&sub) else {
                    return self.send(&ToPhone::error(id, Code::BadRequest, None)).await;
                };
                if chart.page.is_some() {
                    return self.send(&ToPhone::error(id, Code::TooMany, None)).await;
                }
                let taken = if chart.interest.is_some() {
                    lock(&self.allowance).pages.take(now)
                } else {
                    Err(chart.opens_at.saturating_duration_since(now))
                };
                if let Err(wait) = taken {
                    let wait = wait.as_millis() as u64;
                    return self
                        .send(&ToPhone::error(id, Code::RateLimited, Some(wait)))
                        .await;
                }
                chart.page = Some(id);
                let key = chart.key.clone();
                self.hub
                    .desk
                    .ask_older(key, id, sub, before, self.answers.clone());
                Ok(())
            }
            FromPhone::Search { id, query } => {
                // Said here whether that one still waits or runs already: nobody else knows of both.
                if let Some(older) = self.search.replace(id) {
                    self.send(&ToPhone::error(older, Code::Superseded, None))
                        .await?;
                }
                self.hub
                    .desk
                    .ask_search(self.seat.serial(), id, query, self.answers.clone());
                Ok(())
            }
        }
    }

    async fn subscribe(&mut self, wanted: Subscribe) -> Result<(), End> {
        let id = wanted.sub;
        let is_new = id > self.highest;
        self.highest = self.highest.max(id);
        let key = Key::wanted(&wanted.symbol, wanted.timeframe, wanted.session);
        let refusal = match (&key, self.subs.get(&id)) {
            // What is under way says only the number, so that stays one chart's.
            (Ok(key), Some(held)) if held.key != *key => Some(Code::BadRequest),
            (Ok(_), None) if !is_new => Some(Code::BadRequest),
            (Ok(_), None) if self.subs.len() >= MAX_SUBS => Some(Code::TooMany),
            (Ok(_), _) => None,
            (Err(code), _) => Some(*code),
        };
        let key = match (key, refusal) {
            (Ok(key), None) => key,
            (_, code) => {
                self.subs.remove(&id);
                let code = code.unwrap_or(Code::Failed);
                return self.send(&ToPhone::refused(id, code)).await;
            }
        };
        let now = Instant::now();
        // The same chart again starts over; the page it waited for is no longer wanted. It keeps its
        // place while it is replaced, so it is not fetched again.
        let interest = self.subs.remove(&id).and_then(|held| held.interest);
        self.subs.insert(
            id,
            Sub {
                key,
                interest,
                opens_at: now,
                have: wanted.have,
                answered: false,
                next_update: now,
                feed: None,
                page: None,
            },
        );
        Ok(())
    }
}

/// Waits until the roster ends this connection.
async fn closed(seat: &mut Seat) -> Close {
    match seat.close.wait_for(Option::is_some).await {
        Ok(why) => why.unwrap_or(Close::Leaving),
        // The sender only goes when this connection has been replaced or removed, after saying which.
        Err(_) => Close::Leaving,
    }
}

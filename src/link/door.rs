//! The one HTTP request there is, and what is refused before and around it.
//!
//! Whoever is not let in gets the same answer whatever was wrong, so it says nothing about this
//! computer, not even which app answers. Past a rate, nothing is answered at all.

use super::Hub;
use super::pairing::{name, secret};
use super::roster::{Admission, Presented};
use crate::http_server::{HangUp, TokenBucket};
use crate::model::link::Route;
use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Version, header};
use axum::response::Response;
use hyper_util::rt::TokioIo;
use local_charts_market_core::lock::lock;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_util::sync::CancellationToken;

const PATH: &str = "/link";
/// How long a TLS handshake may take, and then the request.
pub(super) const PATIENCE: Duration = Duration::from_secs(5);
/// Connections one address may have that have not signed in, and all addresses of a route together.
const OPEN_EACH: usize = 4;
const OPEN_IN_ALL: usize = 16;
/// Connections one address may make at once, and then in a second.
const CONNECTIONS: u32 = 20;
const CONNECTIONS_PER_SECOND: f64 = 2.0;
/// Refusals one address is given at once, and then in a second. Past them it is closed without a word.
const REFUSALS: u32 = 10;
const REFUSALS_PER_SECOND: f64 = 0.1;
/// Addresses remembered before those with nothing against them are forgotten, and at most.
const ADDRESSES: usize = 256;
const MOST_ADDRESSES: usize = 1_024;

struct Caller {
    connections: TokenBucket,
    refusals: TokenBucket,
    last: Instant,
}

impl Caller {
    fn new(now: Instant) -> Self {
        Self {
            connections: TokenBucket::new(CONNECTIONS, CONNECTIONS_PER_SECOND),
            refusals: TokenBucket::new(REFUSALS, REFUSALS_PER_SECOND),
            last: now,
        }
    }
}

struct Open {
    ip: IpAddr,
    /// Its request has arrived. Until then it may have to make way.
    asked: bool,
    end: CancellationToken,
}

#[derive(Default)]
struct Ledger {
    callers: HashMap<IpAddr, Caller>,
    /// The connections that have not signed in, the oldest first.
    open: BTreeMap<u64, Open>,
    serial: u64,
}

impl Ledger {
    /// The record of `ip`. A full table forgets who has been away the longest and turns nobody away.
    fn caller(&mut self, ip: IpAddr, now: Instant) -> &mut Caller {
        if !self.callers.contains_key(&ip) {
            let open = &self.open;
            let is_open = |ip: &IpAddr| open.values().any(|held| held.ip == *ip);
            if self.callers.len() >= ADDRESSES {
                self.callers.retain(|ip, caller| {
                    is_open(ip) || !caller.connections.is_full(now) || !caller.refusals.is_full(now)
                });
            }
            if self.callers.len() >= MOST_ADDRESSES
                && let Some(oldest) = self
                    .callers
                    .iter()
                    .filter(|(ip, _)| !is_open(ip))
                    .min_by_key(|(_, caller)| caller.last)
                    .map(|(ip, _)| *ip)
            {
                self.callers.remove(&oldest);
            }
        }
        let caller = self.callers.entry(ip).or_insert_with(|| Caller::new(now));
        caller.last = now;
        caller
    }
}

/// Who may connect at all, by address. Each route has its own, so a device on the home network cannot
/// take the places of phones that come through Tailscale.
///
/// Addresses are counted one by one, those of IPv6 too: all of a home network share one /64, and
/// counting that as one caller would let any device in it lock the phone out. Somebody with many
/// addresses is met by [`Self::enter`] ending the oldest connection that has said nothing.
#[derive(Default)]
pub(super) struct Gate(Mutex<Ledger>);

/// The gate of each route.
#[derive(Default)]
pub(super) struct Gates {
    lan: Arc<Gate>,
    tailscale: Arc<Gate>,
}

impl Gates {
    pub(super) fn of(&self, route: Route) -> &Arc<Gate> {
        match route {
            Route::Lan => &self.lan,
            Route::Tailscale => &self.tailscale,
        }
    }
}

struct Place {
    gate: Arc<Gate>,
    serial: u64,
    ip: IpAddr,
}

impl Drop for Place {
    fn drop(&mut self) {
        lock(&self.gate.0).open.remove(&self.serial);
    }
}

/// A connection that has not signed in. Dropping the last of its copies makes room.
#[derive(Clone)]
pub(super) struct Entering(Arc<Place>);

impl Entering {
    /// Its request is here: it no longer makes way for others.
    fn asked(&self) {
        if let Some(open) = lock(&self.0.gate.0).open.get_mut(&self.0.serial) {
            open.asked = true;
        }
    }

    /// Whether one more refusal is answered.
    fn may_refuse(&self, now: Instant) -> bool {
        lock(&self.0.gate.0)
            .caller(self.0.ip, now)
            .refusals
            .take(now)
            .is_ok()
    }
}

impl Gate {
    /// Asked before the TLS handshake, so a flood costs no signatures. `end` ends the connection, which
    /// happens when all places are taken and this is the oldest that has not said what it wants.
    pub(super) fn enter(
        self: &Arc<Self>,
        ip: IpAddr,
        now: Instant,
        end: CancellationToken,
    ) -> Option<Entering> {
        let ip = ip.to_canonical();
        let mut ledger = lock(&self.0);
        if ledger.caller(ip, now).connections.take(now).is_err()
            || ledger.open.values().filter(|held| held.ip == ip).count() >= OPEN_EACH
        {
            return None;
        }
        if ledger.open.len() >= OPEN_IN_ALL {
            let silent = ledger
                .open
                .iter()
                .find(|(_, held)| !held.asked)
                .map(|(serial, _)| *serial)?;
            if let Some(held) = ledger.open.remove(&silent) {
                held.end.cancel();
            }
        }
        ledger.serial += 1;
        let serial = ledger.serial;
        let asked = false;
        ledger.open.insert(serial, Open { ip, asked, end });
        Some(Entering(Arc::new(Place {
            gate: Arc::clone(self),
            serial,
            ip,
        })))
    }
}

/// The routes of one listener: every request goes to the same place. `left` fires when the address goes.
pub(super) fn router(hub: Arc<Hub>, left: CancellationToken) -> Router {
    Router::new().fallback(move |request: Request| {
        let (hub, left) = (Arc::clone(&hub), left.clone());
        async move { answer(hub, left, request).await }
    })
}

async fn answer(hub: Arc<Hub>, left: CancellationToken, mut request: Request) -> Response {
    let entering = request.extensions().get::<Entering>().cloned();
    if let Some(entering) = &entering {
        entering.asked();
    }
    let hang_up = request.extensions().get::<HangUp>().cloned();
    let presented = presented(&request);
    let Some((phone, accept)) = let_in(&hub, presented).await else {
        // A refusal tells a paired phone to pair again. While the link ends nobody is judged, so nobody
        // is answered: to a phone that is a computer it cannot reach, which it tries again.
        let may_answer = !hub.roster.is_ending()
            && entering.is_some_and(|entering| entering.may_refuse(Instant::now()));
        return refuse(may_answer, hang_up).await;
    };
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        if let Ok(stream) = upgrade.await {
            super::connection::serve(hub, TokioIo::new(stream), phone, left).await;
        }
    });
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = response.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    response
}

/// The refusal: always this, byte for byte apart from the date. The connection ends without a word
/// unless `may_answer`.
async fn refuse(may_answer: bool, hang_up: Option<HangUp>) -> Response {
    if !may_answer && let Some(hang_up) = hang_up {
        match hang_up.now().await {}
    }
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));
    response
}

/// What a request that asks for the right thing presents, and the answer to its WebSocket key.
fn presented(request: &Request) -> Option<(Presented, HeaderValue)> {
    let headers = request.headers();
    let says = |name: header::HeaderName, word: &str| {
        one(headers, name.as_str()).is_some_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(word))
        })
    };
    let asks = request.method() == Method::GET
        && request.version() == Version::HTTP_11
        && request.uri().path() == PATH
        && request.uri().query().is_none()
        && !headers.contains_key(header::ORIGIN)
        && says(header::UPGRADE, "websocket")
        && says(header::CONNECTION, "upgrade")
        && one(headers, "sec-websocket-version") == Some("13");
    let accept = one(headers, "sec-websocket-key")
        .filter(|key| key.len() == 24)
        .map(|key| derive_accept_key(key.as_bytes()))
        .and_then(|accept| HeaderValue::from_str(&accept).ok());
    let key = one(headers, "authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(secret);
    let (true, Some(accept), Some(key)) = (asks, accept, key) else {
        return None;
    };
    let presented = Presented {
        key,
        code: one(headers, "link-code").and_then(secret),
        name: one(headers, "link-name").and_then(name),
    };
    Some((presented, accept))
}

/// The phone that is let in, if one is. For one that pairs, this waits for the user to say it is theirs;
/// it ends early when the phone hangs up, and the phone can ask again.
async fn let_in(
    hub: &Hub,
    presented: Option<(Presented, HeaderValue)>,
) -> Option<(String, HeaderValue)> {
    let (presented, accept) = presented?;
    let roster = Arc::clone(&hub.roster);
    let now_ms = hub.desk.now_ms();
    let fingerprint = *hub.fingerprint.get()?;
    // It writes to the store.
    let admission = tokio::task::spawn_blocking(move || {
        roster.admit(&presented, &fingerprint, Instant::now(), now_ms)
    })
    .await
    .ok()?;
    hub.redraw.notify();
    let phone = match admission {
        Admission::In(phone) => phone,
        Admission::Asked(asked) => asked.answer().await?,
        Admission::Refused => return None,
    };
    Some((phone, accept))
}

/// The value of a header that is there once.
fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then(|| value.to_str().ok())?
}

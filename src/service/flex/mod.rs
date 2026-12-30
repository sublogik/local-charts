//! IBKR's Flex Web Service: past trades as a report, made by IBKR from a query the person set up in
//! Client Portal. It only reports; nothing can be changed through it.
//!
//! A report is asked for, made, and fetched a little later:
//! <https://www.ibkrguides.com/clientportal/performanceandstatements/flex3.htm>. The token stands in
//! the address of every request, so no address, and no error that could hold one, ever leaves this
//! module.

#[cfg(test)]
mod tests;

use crate::service::keychain::data_secrets::DataSecrets;
use crate::service::net::agent::FollowingAgent;
use crate::service::webhook::delivery::SecretStoreError;
use crate::trading::ibkr::flex::{Answer, Refusal, read_answer};
use local_charts_market::url::encode_component;
use local_charts_market_core::lock::lock;
use std::collections::VecDeque;
use std::io::Read;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The one host the token is sent to. The service's answer names an address to go on at; it is not
/// followed, so an answer cannot send the token anywhere else.
const HOST: &str = "ndcdyn.interactivebrokers.com";
const SERVICE: &str = "https://ndcdyn.interactivebrokers.com/AccountManagement/FlexWebService";
const SECRET_ID: &str = "ibkr-flex";

/// The longest stretch one report covers.
pub const DAYS_AT_MOST: i64 = 365;
/// A year of very busy trading is some tens of megabytes.
const MAX_REPORT: u64 = 128 * 1024 * 1024;
/// The service takes one request a second and ten a minute for one token.
const APART: Duration = Duration::from_millis(1_100);
const MINUTE: Duration = Duration::from_secs(61);
const PER_MINUTE: usize = 10;
/// How long a report may take to be made.
const GIVE_UP: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlexError {
    /// No token is saved.
    NoToken,
    /// IBKR could not be reached.
    Network,
    Refused(Refusal),
}

/// Keeps the token for the one host it is sent to.
pub fn save_token(token: &str) -> Result<(), SecretStoreError> {
    DataSecrets::shared().save(SECRET_ID, HOST, token.trim())
}

pub fn remove_token() -> Result<(), SecretStoreError> {
    DataSecrets::shared().remove(SECRET_ID)
}

/// What sends a request, and waits; a test has its own.
trait Wire {
    /// The answer's text, or nothing where IBKR could not be reached.
    fn get(&self, url: &str) -> Option<String>;
    fn wait(&self, time: Duration);
    fn now(&self) -> Instant;
}

struct Web;

static AGENT: LazyLock<FollowingAgent> = LazyLock::new(|| {
    FollowingAgent::new(|config| {
        config
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .https_only(true)
            // The service refuses a request without one.
            .user_agent(concat!("LocalCharts/", env!("CARGO_PKG_VERSION")))
    })
});

impl Wire for Web {
    fn get(&self, url: &str) -> Option<String> {
        let mut answer = AGENT.get_for(url).get(url).call().ok()?;
        if answer.status().as_u16() != 200 {
            return None;
        }
        let mut bytes = Vec::new();
        answer
            .body_mut()
            .as_reader()
            .take(MAX_REPORT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= MAX_REPORT).then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// When the last requests went out, for all callers together.
static SENT: Mutex<VecDeque<Instant>> = Mutex::new(VecDeque::new());

/// Fetches the report of `query` for the days from `from` to `to`, both `yyyymmdd` and both in it.
/// Blocks for as long as IBKR takes to make it, minutes at the most: run it on a worker of its own.
pub fn fetch(query: &str, from: &str, to: &str) -> Result<String, FlexError> {
    let token = DataSecrets::shared()
        .read(SECRET_ID, HOST)
        .filter(|token| !token.is_empty())
        .ok_or(FlexError::NoToken)?;
    fetch_with(&Web, &SENT, &token, query, from, to)
}

fn fetch_with(
    wire: &dyn Wire,
    sent: &Mutex<VecDeque<Instant>>,
    token: &str,
    query: &str,
    from: &str,
    to: &str,
) -> Result<String, FlexError> {
    let token = encode_component(token);
    let query = encode_component(query.trim());
    let started = wire.now();
    let ask = format!("{SERVICE}/SendRequest?t={token}&q={query}&fd={from}&td={to}&v=3");
    let reference = loop {
        match read_answer(&send(wire, sent, &ask)?) {
            Answer::Reference(reference) => break reference,
            Answer::Refused(why) => wait_or_give_up(wire, started, why)?,
            Answer::Report => return Err(FlexError::Refused(Refusal::Unreadable)),
        }
    };
    let fetch = format!("{SERVICE}/GetStatement?t={token}&q={reference}&v=3");
    loop {
        let text = send(wire, sent, &fetch)?;
        match read_answer(&text) {
            Answer::Report => return Ok(text),
            Answer::Refused(why) => wait_or_give_up(wire, started, why)?,
            Answer::Reference(_) => return Err(FlexError::Refused(Refusal::Unreadable)),
        }
    }
}

fn wait_or_give_up(wire: &dyn Wire, started: Instant, why: Refusal) -> Result<(), FlexError> {
    let pause = match why {
        Refusal::NotYet => Duration::from_secs(5),
        Refusal::TooMany => MINUTE,
        _ => return Err(FlexError::Refused(why)),
    };
    if wire.now() + pause > started + GIVE_UP {
        return Err(FlexError::Refused(why));
    }
    wire.wait(pause);
    Ok(())
}

fn send(wire: &dyn Wire, sent: &Mutex<VecDeque<Instant>>, url: &str) -> Result<String, FlexError> {
    loop {
        let now = wire.now();
        let mut sent = lock(sent);
        while sent.front().is_some_and(|at| now - *at >= MINUTE) {
            sent.pop_front();
        }
        let ready = [
            sent.back().map(|at| *at + APART),
            (sent.len() >= PER_MINUTE).then(|| sent[sent.len() - PER_MINUTE] + MINUTE),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(now);
        if ready <= now {
            sent.push_back(now);
            break;
        }
        drop(sent);
        wire.wait(ready - now);
    }
    wire.get(url).ok_or(FlexError::Network)
}

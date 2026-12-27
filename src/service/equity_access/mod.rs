//! Personal market feeds. Saved secrets go through the platform key store. Access
//! tokens for Schwab are short-lived, only in memory and refreshed once per login.
use super::keychain::api_keys::{self, ApiKeyStore};
use super::net::schwab::exchange;
use super::notify::Notify;
use super::work_queue::{self, Pending};
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::{CandleRequest, CandleSource};
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Timeframe, VenueSymbol};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::Url;

#[cfg(test)]
mod tests;

pub const REDIRECT: &str = "https://127.0.0.1:8182";
const AUTHORIZE: &str = "https://api.schwabapi.com/v1/oauth/authorize";

pub enum Request {
    Inspect(DataSource),
    SaveMassive(String),
    Connect(Challenge, String),
    Forget(DataSource),
    Check(DataSource),
}

#[derive(Debug, Eq, PartialEq)]
pub enum Failure {
    Callback,
    Network,
    Rejected,
    Storage,
    Data(ProviderError),
}

/// No Debug or Serialize for transient authorizations or secrets held by a form.
pub struct Challenge {
    login: Login,
    state: String,
    began: Instant,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Login {
    pub client_id: String,
    pub secret: String,
    refresh: String,
}

#[derive(Deserialize)]
pub(super) struct Tokens {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: u64,
    #[serde(default)]
    refresh_token: Option<String>,
}

pub(super) enum Grant<'a> {
    Code(&'a str),
    Refresh(&'a str),
}

struct Access {
    until: Instant,
    bearer: String,
}

// Login replacement, removal and refresh cover the same transaction. No UI thread
// waits on this lock. A late refresh can never put back a removed credential.
struct SchwabSession(Mutex<Option<Access>>);
static SESSION: SchwabSession = SchwabSession(Mutex::new(None));

impl Challenge {
    pub fn begin(client: &str, secret: &str) -> Result<Self, Failure> {
        let (client, secret) = (client.trim(), secret.trim());
        if client.is_empty()
            || secret.is_empty()
            || client.contains(':')
            || !client
                .bytes()
                .chain(secret.bytes())
                .all(|b| b.is_ascii_graphic())
        {
            return Err(Failure::Rejected);
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| Failure::Rejected)?;
        Ok(Self {
            login: Login {
                client_id: client.to_owned(),
                secret: secret.to_owned(),
                refresh: String::new(),
            },
            state: random.iter().map(|b| format!("{b:02x}")).collect(),
            began: Instant::now(),
        })
    }

    pub fn url(&self) -> String {
        let mut url = Url::parse(AUTHORIZE).expect("fixed Schwab endpoint");
        url.query_pairs_mut()
            .append_pair("client_id", &self.login.client_id)
            .append_pair("redirect_uri", REDIRECT)
            .append_pair("response_type", "code")
            .append_pair("state", &self.state);
        url.to_string()
    }

    fn code(&self, callback: &str) -> Result<String, Failure> {
        if self.began.elapsed() > Duration::from_secs(600) || callback.len() > 16384 {
            return Err(Failure::Callback);
        }
        let returned = Url::parse(callback.trim()).map_err(|_| Failure::Callback)?;
        let mut base = returned.clone();
        base.set_query(None);
        if base != Url::parse(REDIRECT).expect("fixed callback") {
            return Err(Failure::Callback);
        }
        let (mut code, mut state) = (None, None);
        for (key, value) in returned.query_pairs() {
            match key.as_ref() {
                "code" if code.is_none() => code = Some(value.into_owned()),
                "state" if state.is_none() => state = Some(value.into_owned()),
                "code" | "state" | "error" => return Err(Failure::Callback),
                _ => {}
            }
        }
        if state.as_ref() != Some(&self.state) {
            return Err(Failure::Callback);
        }
        code.filter(|v| !v.trim().is_empty())
            .ok_or(Failure::Callback)
    }
}

fn accept(login: &mut Login, tokens: Tokens, store: &ApiKeyStore) -> Result<Access, Failure> {
    if let Some(refresh) = tokens.refresh_token.filter(|s| !s.is_empty()) {
        if login.refresh != refresh {
            login.refresh = refresh;
            let json = serde_json::to_string(login).map_err(|_| Failure::Storage)?;
            store.save(&json).map_err(|_| Failure::Storage)?;
        }
    }
    if login.refresh.is_empty() {
        return Err(Failure::Rejected);
    }
    Ok(Access {
        until: Instant::now() + Duration::from_secs(tokens.expires_in.saturating_sub(60)),
        bearer: tokens.access_token,
    })
}

impl SchwabSession {
    fn connect(
        &self,
        mut challenge: Challenge,
        callback: &str,
        store: &ApiKeyStore,
        send: impl FnOnce(&Login, Grant<'_>) -> Result<Tokens, Failure>,
    ) -> Result<(), Failure> {
        let code = challenge.code(callback)?;
        let mut active = lock(&self.0);
        let response = send(&challenge.login, Grant::Code(&code)).map_err(|e| {
            crate::service::diagnostics::record_provider(
                DataSource::Schwab,
                "oauth connect",
                "failed",
                &format!("{e:?}"),
            );
            e
        })?;
        let access = accept(&mut challenge.login, response, store)?;
        *active = Some(access);
        crate::service::diagnostics::record_provider(DataSource::Schwab, "oauth connect", "ok", "");
        Ok(())
    }

    fn bearer(
        &self,
        store: &ApiKeyStore,
        send: impl FnOnce(&Login, Grant<'_>) -> Result<Tokens, Failure>,
    ) -> Result<String, ProviderError> {
        let error = |kind| ProviderError::new(DataSource::Schwab, kind);
        let mut active = lock(&self.0);
        if let Some(current) = &*active
            && Instant::now() < current.until
        {
            return Ok(current.bearer.clone());
        }
        let json = store
            .api_key()
            .ok_or_else(|| error(ErrorKind::MissingKey))?;
        let mut login: Login =
            serde_json::from_str(&json).map_err(|_| error(ErrorKind::Unauthorized))?;
        let tokens = send(&login, Grant::Refresh(&login.refresh)).map_err(|e| {
            crate::service::diagnostics::record_provider(
                DataSource::Schwab,
                "oauth refresh",
                "failed",
                &format!("{e:?}"),
            );
            match e {
                Failure::Network => error(ErrorKind::Transport(
                    local_charts_market::ports::http::Error::Network("Schwab OAuth".into()),
                )),
                _ => error(ErrorKind::Unauthorized),
            }
        })?;
        let access =
            accept(&mut login, tokens, store).map_err(|_| error(ErrorKind::Unauthorized))?;
        crate::service::diagnostics::record_provider(DataSource::Schwab, "oauth refresh", "ok", "");
        let result = access.bearer.clone();
        *active = Some(access);
        Ok(result)
    }

    fn invalidate(&self, rejected: &str) {
        let mut active = lock(&self.0);
        if active
            .as_ref()
            .is_some_and(|current| current.bearer == rejected)
        {
            *active = None;
            crate::service::diagnostics::record_provider(
                DataSource::Schwab,
                "token invalidated",
                "HTTP 401",
                "cleared cached bearer token",
            );
        }
    }

    fn forget(&self, store: &ApiKeyStore) -> Result<(), Failure> {
        let mut active = lock(&self.0);
        store.remove().map_err(|_| Failure::Storage)?;
        *active = None;
        Ok(())
    }
}

pub(super) fn token(source: DataSource) -> Result<String, ProviderError> {
    let missing = || ProviderError::new(source, ErrorKind::MissingKey);
    match source {
        DataSource::Massive => ApiKeyStore::massive().api_key().ok_or_else(missing),
        DataSource::Schwab => SESSION.bearer(ApiKeyStore::schwab(), exchange),
        _ => Err(missing()),
    }
}

pub(super) fn invalidate(source: DataSource, rejected: &str) {
    if source == DataSource::Schwab {
        SESSION.invalidate(rejected);
    }
}
fn check(source: DataSource) -> Result<(), Failure> {
    let stock = VenueSymbol::new(source, "SPY");
    let request = CandleRequest::latest(&stock, Timeframe::DAY_1, 2);
    let got = match source {
        DataSource::Schwab => super::wiring::venues().schwab.fetch_candles(&request),
        DataSource::Massive => super::wiring::venues().massive.fetch_candles(&request),
        _ => return Err(Failure::Rejected),
    }
    .map_err(Failure::Data)?;
    if got.is_empty() {
        return Err(Failure::Data(ProviderError::new(source, ErrorKind::NoData)));
    }
    Ok(())
}

pub fn configured(source: DataSource) -> Option<bool> {
    api_keys::key_stamp(source).and_then(|stamp| stamp.configured)
}

/// A new grant uses only the app credentials. A cancelled or failed sign-in
/// must neither overwrite the previous login nor inherit its refresh token.
fn saved_challenge(store: &ApiKeyStore) -> Result<Challenge, Failure> {
    let saved = store.api_key().ok_or(Failure::Storage)?;
    let login: Login = serde_json::from_str(&saved).map_err(|_| Failure::Storage)?;
    Challenge::begin(&login.client_id, &login.secret)
}

pub fn reconnect(notify: Notify) -> Pending<Result<Challenge, Failure>> {
    work_queue::SNAPSHOTS.start(Some(notify), || saved_challenge(ApiKeyStore::schwab()))
}

pub fn submit(request: Request, notify: Notify) -> Pending<Result<(), Failure>> {
    if let Request::Check(source) = request {
        return work_queue::start_for(source, Some(notify), move || check(source));
    }
    work_queue::SNAPSHOTS.start(Some(notify), move || match request {
        Request::Inspect(source) => {
            api_keys::sample_key(source);
            Ok(())
        }
        Request::SaveMassive(value) => {
            let key = value.trim();
            if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
                return Err(Failure::Rejected);
            }
            ApiKeyStore::massive()
                .save(key)
                .map_err(|_| Failure::Storage)
        }
        Request::Connect(challenge, callback) => {
            SESSION.connect(challenge, &callback, ApiKeyStore::schwab(), exchange)
        }
        Request::Forget(DataSource::Massive) => ApiKeyStore::massive()
            .remove()
            .map_err(|_| Failure::Storage),
        Request::Forget(DataSource::Schwab) => SESSION.forget(ApiKeyStore::schwab()),
        _ => Err(Failure::Rejected),
    })
}

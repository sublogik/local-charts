use super::*;
use crate::service::keychain::api_keys::{MemoryBackend, SCHWAB_OAUTH};
use crate::service::net::schwab::mock_exchange;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// A one-use HTTP server on loopback with deliberately fake credentials. This
/// exercises the actual HTTP agent and form encoder without a developer account.
fn local_exchange(
    login: &Login,
    grant: Grant<'_>,
    expected: &'static str,
    status: u16,
    reply: &'static str,
) -> Result<Tokens, Failure> {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = server.local_addr().unwrap();
    server.set_nonblocking(true).unwrap();
    let peer = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let (mut client, remote) = loop {
            match server.accept() {
                Ok(client) => break client,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(e) => panic!("No loopback token request: {e}"),
            }
        };
        assert!(remote.ip().is_loopback());
        // Windows gives accepted sockets the listener's nonblocking mode.
        // Accept can finish before any part of the mock request has arrived.
        client.set_nonblocking(false).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut request = BufReader::new(&client);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "POST /v1/oauth/token HTTP/1.1");
        let mut headers = std::collections::HashMap::new();
        loop {
            line.clear();
            assert_ne!(request.read_line(&mut line).unwrap(), 0);
            if line.trim().is_empty() {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            headers.insert(name.trim().to_lowercase(), value.trim().to_string());
        }
        assert_eq!(
            headers["authorization"],
            format!("Basic {}", STANDARD.encode("fixture:fixture-secret"))
        );
        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
        let mut bytes = vec![0; headers["content-length"].parse::<usize>().unwrap()];
        request.read_exact(&mut bytes).unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), expected);
        write!(client, "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
    });
    let result = mock_exchange(address, login, grant);
    peer.join().unwrap();
    result
}

const CODE_POST: &str =
    "grant_type=authorization_code&code=aa%2Bbb%40&redirect_uri=https%3A%2F%2F127.0.0.1%3A8182";
const FIRST: &str = r#"{"access_token":"sample-access","token_type":"Bearer","expires_in":1800,"refresh_token":"sample-refresh","scope":"marketdata"}"#;
const NEXT: &str = r#"{"access_token":"sample-new","token_type":"Bearer","expires_in":1800,"refresh_token":"rotated"}"#;

fn attempt() -> (Challenge, String) {
    let challenge = Challenge::begin("fixture", "fixture-secret").unwrap();
    let auth = Url::parse(&challenge.url()).unwrap();
    assert_eq!(auth.host_str(), Some("api.schwabapi.com"));
    assert_eq!(auth.path(), "/v1/oauth/authorize");
    let query: std::collections::HashMap<_, _> = auth.query_pairs().collect();
    assert_eq!(query["redirect_uri"], REDIRECT);
    assert_eq!(query["client_id"], "fixture");
    assert_eq!(query["response_type"], "code");
    let callback = format!(
        "{REDIRECT}/?code=aa%2Bbb%40&session=test&state={}",
        query["state"]
    );
    (challenge, callback)
}

#[test]
fn schwab_login_refresh_coalescing_restart_and_forget_use_only_local_fixtures() {
    let store = ApiKeyStore::with_backend(SCHWAB_OAUTH, Box::new(MemoryBackend::default()));
    let session = SchwabSession(Mutex::new(None));
    let (challenge, callback) = attempt();
    session
        .connect(challenge, &callback, &store, |login, grant| {
            local_exchange(login, grant, CODE_POST, 200, FIRST)
        })
        .unwrap();
    assert_eq!(
        session
            .bearer(&store, |_, _| panic!("early refresh"))
            .unwrap(),
        "sample-access"
    );
    assert!(!store.api_key().unwrap().contains("sample-access"));
    let prior = store.api_key().unwrap();
    let retry = saved_challenge(&store).unwrap();
    assert_eq!(retry.login.client_id, "fixture");
    assert!(retry.login.refresh.is_empty());
    assert!(!retry.url().contains("fixture-secret"));
    assert_eq!(retry.code(&callback), Err(Failure::Callback));
    assert_ne!(retry.state, saved_challenge(&store).unwrap().state);
    assert_eq!(store.api_key().as_deref(), Some(prior.as_str()));
    lock(&session.0).as_mut().unwrap().until = Instant::now();
    let calls = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let token = session
                    .bearer(&store, |login, grant| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        local_exchange(
                            login,
                            grant,
                            "grant_type=refresh_token&refresh_token=sample-refresh",
                            200,
                            NEXT,
                        )
                    })
                    .unwrap();
                assert_eq!(token, "sample-new");
            });
        }
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let restarted = SchwabSession(Mutex::new(None));
    let token = restarted
        .bearer(&store, |login, grant| {
            local_exchange(
                login,
                grant,
                "grant_type=refresh_token&refresh_token=rotated",
                200,
                NEXT,
            )
        })
        .unwrap();
    assert_eq!(token, "sample-new");
    restarted.forget(&store).unwrap();
    assert!(store.api_key().is_none());
    assert!(matches!(saved_challenge(&store), Err(Failure::Storage)));
    let error = restarted
        .bearer(&store, |_, _| panic!("forgotten login was reused"))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::MissingKey);
}

#[test]
fn schwab_refused_or_invalid_logins_never_save_a_partial_connection() {
    let store = ApiKeyStore::with_backend(SCHWAB_OAUTH, Box::new(MemoryBackend::default()));
    let session = SchwabSession(Mutex::new(None));
    for (status, response, reason) in [
        (400, r#"{"error":"invalid_grant"}"#, Failure::Rejected),
        (401, "denied", Failure::Rejected),
        (429, "wait", Failure::Network),
        (200, "invalid", Failure::Rejected),
        (
            200,
            r#"{"access_token":"a","expires_in":1800,"token_type":"bearer"}"#,
            Failure::Rejected,
        ),
    ] {
        let (challenge, callback) = attempt();
        let result = session.connect(challenge, &callback, &store, |login, grant| {
            local_exchange(login, grant, CODE_POST, status, response)
        });
        assert_eq!(result.unwrap_err(), reason);
        assert!(store.api_key().is_none());
        assert!(lock(&session.0).is_none());
    }
}

#[test]
fn only_an_authorization_for_the_current_login_and_callback_is_accepted() {
    let attempt = Challenge::begin("client", "example-secret").unwrap();
    let url = attempt.url();
    assert!(url.starts_with("https://api.schwabapi.com/v1/oauth/authorize?"));
    assert!(!url.contains("example-secret"));
    let callback = format!("{REDIRECT}/?code=a%2Bb%40&state={}", attempt.state);
    assert_eq!(attempt.code(&callback).unwrap(), "a+b@");
    for bad in [
        callback.replace("8182", "5000"),
        callback.replace("127.0.0.1", "example.org"),
        callback.replace("https:", "http:"),
        callback.replace(&attempt.state, "unrelated"),
        callback.replace("code=", "different="),
        format!("{callback}&error=denied"),
        format!("{callback}&code=second"),
        format!("{callback}#fragment"),
    ] {
        assert_eq!(attempt.code(&bad), Err(Failure::Callback));
    }
}

#[test]
fn refresh_rotates_only_long_term_material_in_a_memory_backend() {
    let store = ApiKeyStore::with_backend(SCHWAB_OAUTH, Box::new(MemoryBackend::default()));
    let mut login = Challenge::begin("client", "application").unwrap().login;
    let tokens = |next: Option<&str>| Tokens {
        access_token: "transient".to_string(),
        token_type: "Bearer".to_owned(),
        expires_in: 1800,
        refresh_token: next.map(str::to_owned),
    };
    assert!(accept(&mut login, tokens(None), &store).is_err());
    for (next, expected) in [
        (Some("first"), "first"),
        (None, "first"),
        (Some("second"), "second"),
    ] {
        let access = accept(&mut login, tokens(next), &store).unwrap();
        assert!(access.until > Instant::now());
        let saved = store.api_key().unwrap();
        assert!(!saved.contains("transient"));
        assert_eq!(
            serde_json::from_str::<Login>(&saved).unwrap().refresh,
            expected
        );
    }
}

#[test]
fn schwab_invalidate_clears_matching_token_and_preserves_newer_token() {
    let store = ApiKeyStore::with_backend(SCHWAB_OAUTH, Box::new(MemoryBackend::default()));
    let session = SchwabSession(Mutex::new(None));
    let (challenge, callback) = attempt();
    session
        .connect(challenge, &callback, &store, |login, grant| {
            local_exchange(login, grant, CODE_POST, 200, FIRST)
        })
        .unwrap();
    session.invalidate("stale-token");
    assert_eq!(
        session
            .bearer(&store, |_, _| panic!("must not refresh for wrong token"))
            .unwrap(),
        "sample-access"
    );
    session.invalidate("sample-access");
    let refreshed = session
        .bearer(&store, |login, grant| {
            local_exchange(
                login,
                grant,
                "grant_type=refresh_token&refresh_token=sample-refresh",
                200,
                NEXT,
            )
        })
        .unwrap();
    assert_eq!(refreshed, "sample-new");
}

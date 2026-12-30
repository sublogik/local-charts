//! Private, user-selected workspace servers. The bearer is scoped to the
//! configured HTTPS origin. No redirects, cookies, query strings or telemetry.

use super::agent::FollowingAgent;
use std::sync::LazyLock;
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Issue {
    Address,
    Network,
    Permission,
    Missing,
    /// The token was right, but another pairing code's workspace is here.
    Occupied,
    Full,
    RateLimited,
    Invalid,
}

/// The same limits as the Android app. A full packet takes minutes on a slow connection, so a
/// request ends for going quiet; the total only bounds one that never does.
const TOTAL: Duration = Duration::from_secs(3 * 60);
const CONNECT: Duration = Duration::from_secs(9);
const QUIET_READ: Duration = Duration::from_secs(15);
const QUIET_WRITE: Duration = Duration::from_secs(30);

fn agent(first_reply: Duration) -> FollowingAgent {
    FollowingAgent::new(move |config| {
        config
            .timeout_global(Some(TOTAL))
            .timeout_resolve(Some(CONNECT))
            .timeout_connect(Some(CONNECT))
            .timeout_per_read(Some(first_reply))
            .timeout_per_write(Some(QUIET_WRITE))
            .http_status_as_error(false)
    })
}

static DOWNLOADS: LazyLock<FollowingAgent> = LazyLock::new(|| agent(QUIET_READ));
/// The system may still be sending a packet after the last write returned: nothing comes back
/// until the server has all of it.
static UPLOADS: LazyLock<FollowingAgent> = LazyLock::new(|| agent(TOTAL));

/// What a reply that is not a success means.
fn refusal(status: u16) -> Issue {
    match status {
        401 | 403 => Issue::Permission,
        404 => Issue::Missing,
        409 => Issue::Occupied,
        413 | 507 => Issue::Full,
        429 => Issue::RateLimited,
        500..=599 => Issue::Network,
        _ => Issue::Invalid,
    }
}

pub(crate) fn origin(address: &str) -> Result<String, Issue> {
    let input = address.trim();
    if input.len() > 512
        || input.contains(['@', '\\', '?', '#'])
        || input.chars().any(char::is_control)
    {
        return Err(Issue::Address);
    }
    let url = url::Url::parse(input).map_err(|_| Issue::Address)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || url.path() != "/"
        || url.username() != ""
        || url.password().is_some()
        || !input
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
        || input[8..].trim_end_matches('/').contains('/')
    {
        return Err(Issue::Address);
    }
    Ok(url.origin().ascii_serialization())
}

pub(crate) struct Endpoint {
    base: String,
    auth: Zeroizing<String>,
}

impl Endpoint {
    pub(crate) fn new(address: &str, token: &str, vault: &str) -> Result<Self, Issue> {
        if !(24..=256).contains(&token.len())
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c))
            || vault.len() != 32
            || !vault.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(Issue::Permission);
        }
        Ok(Self {
            base: format!("{}/v1/{vault}", origin(address)?),
            auth: Zeroizing::new(format!("Bearer {token}")),
        })
    }

    pub(crate) fn request(
        &self,
        id: Option<&str>,
        upload: Option<&[u8]>,
        max: usize,
    ) -> Result<Vec<u8>, Issue> {
        let url = match id {
            Some(id) if id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()) => {
                format!("{}/{id}", self.base)
            }
            Some(_) => return Err(Issue::Invalid),
            None if upload.is_none() => self.base.clone(),
            None => return Err(Issue::Invalid),
        };
        // get_for builds the shared proxy/DNS-aware client with zero redirects.
        let client = if upload.is_some() {
            UPLOADS.get_for(&url)
        } else {
            DOWNLOADS.get_for(&url)
        };
        let mut response = match upload {
            Some(bytes) => client
                .put(&url)
                .header("Authorization", self.auth.as_str())
                .header("Content-Type", "application/octet-stream")
                .send(bytes),
            None => client
                .get(&url)
                .header("Authorization", self.auth.as_str())
                .header("Cache-Control", "no-store")
                .call(),
        }
        .map_err(|_| Issue::Network)?;
        match response.status().as_u16() {
            200..=204 if upload.is_some() => Ok(Vec::new()),
            200 => response
                .body_mut()
                .with_config()
                .limit(max as u64)
                .read_to_vec()
                .map_err(|_| Issue::Network),
            status => Err(refusal(status)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_with_another_workspace_is_told_from_a_wrong_token_and_a_broken_file() {
        assert_eq!(refusal(409), Issue::Occupied);
        assert_eq!(refusal(401), Issue::Permission);
        assert_eq!(refusal(403), Issue::Permission);
        assert_eq!(refusal(507), Issue::Full);
        assert_eq!(refusal(418), Issue::Invalid);
    }

    /// A server that answers a request `delay` after it has all of it, and sends the body in two
    /// parts that far apart.
    fn slow_server(delay: Duration) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = [0; 4096];
                let _ = stream.read(&mut head);
                std::thread::sleep(delay);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nab",
                );
                std::thread::sleep(delay);
                let _ = stream.write_all(b"cd");
            }
        });
        address
    }

    #[test]
    fn a_request_is_ended_for_silence_and_not_for_being_slow() {
        let url = slow_server(Duration::from_millis(400));
        let read = |quiet: u64| {
            let mut reply = agent(Duration::from_millis(quiet))
                .get_for(&url)
                .get(&url)
                .call()?;
            reply.body_mut().read_to_vec()
        };
        // 800 ms in all, never quiet for 700.
        assert_eq!(read(700).unwrap(), b"abcd");
        assert!(read(100).is_err());
    }

    #[test]
    fn server_tokens_are_only_used_for_an_explicit_https_origin() {
        assert_eq!(
            origin(" https://Vault.example:443/ ").unwrap(),
            "https://vault.example"
        );
        assert_eq!(
            origin("https://vault.example:8443").unwrap(),
            "https://vault.example:8443"
        );
        for invalid in [
            "http://example.org",
            "https://me:secret@host",
            "https://example.org/#token",
            "https://example.org/?auth=abc",
            "https://host/private",
            "https://host/../",
            "file:///tmp",
            "example.org",
            "https://one\\two",
        ] {
            assert_eq!(origin(invalid), Err(Issue::Address));
        }
    }
}

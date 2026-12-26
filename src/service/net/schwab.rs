//! The one token endpoint. No redirects, bodies in errors or authorization
//! parameters in the URL. This login never calls a brokerage account endpoint.
use super::super::equity_access::{Failure, Grant, Login, REDIRECT, Tokens};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::io::Read;
use std::time::Duration;

const TOKEN: &str = "https://api.schwabapi.com/v1/oauth/token";

fn form(grant: Grant<'_>) -> String {
    let mut data = url::form_urlencoded::Serializer::new(String::new());
    match grant {
        Grant::Code(code) => {
            data.append_pair("grant_type", "authorization_code")
                .append_pair("code", code)
                .append_pair("redirect_uri", REDIRECT);
        }
        Grant::Refresh(previous) => {
            data.append_pair("grant_type", "refresh_token")
                .append_pair("refresh_token", previous);
        }
    }
    data.finish()
}

fn parse(status: u16, bytes: &[u8]) -> Result<Tokens, Failure> {
    match status {
        200 => {}
        400 | 401 | 403 => return Err(Failure::Rejected),
        _ => return Err(Failure::Network),
    }
    let tokens: Tokens = serde_json::from_slice(bytes).map_err(|_| Failure::Rejected)?;
    if !tokens.token_type.eq_ignore_ascii_case("bearer")
        || tokens.access_token.is_empty()
        || !tokens.access_token.bytes().all(|c| c.is_ascii_graphic())
        || tokens.expires_in <= 60
        || tokens.expires_in > 86400
    {
        return Err(Failure::Rejected);
    }
    Ok(tokens)
}

pub(in crate::service) fn exchange(login: &Login, grant: Grant<'_>) -> Result<Tokens, Failure> {
    post_token(TOKEN, login, grant)
}

#[cfg(test)]
pub(in crate::service) fn mock_exchange(
    address: std::net::SocketAddr,
    login: &Login,
    grant: Grant<'_>,
) -> Result<Tokens, Failure> {
    assert!(address.ip().is_loopback());
    post_token(&format!("http://{address}/v1/oauth/token"), login, grant)
}

fn post_token(url: &str, login: &Login, grant: Grant<'_>) -> Result<Tokens, Failure> {
    let client = super::agent::for_url(url, |config| {
        config
            .timeout_global(Some(Duration::from_secs(20)))
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .user_agent("Local Charts")
    });
    let auth = STANDARD.encode(format!("{}:{}", login.client_id, login.secret));
    let mut response = client
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .header("Authorization", format!("Basic {auth}"))
        .send(form(grant).as_str())
        .map_err(|_| Failure::Network)?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(65_536)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Network)?;
    parse(status, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_fields_are_encoded_once_and_the_callback_matches_exactly() {
        let body = form(Grant::Code("a+b/@="));
        let pairs: std::collections::HashMap<_, _> =
            url::form_urlencoded::parse(body.as_bytes()).collect();
        assert_eq!(pairs.get("code").unwrap(), "a+b/@=");
        assert_eq!(pairs.get("redirect_uri").unwrap(), REDIRECT);
        assert!(!form(Grant::Refresh("old")).contains("redirect_uri"));
    }

    #[test]
    fn a_failed_exchange_never_includes_response_fields() {
        for status in [400, 401, 403, 429, 500] {
            assert!(parse(status, b"private").is_err());
        }
        assert!(
            parse(
                200,
                br#"{"access_token":"x","token_type":"bearer","expires_in":1800}"#
            )
            .is_ok()
        );
        assert!(
            parse(
                200,
                br#"{"access_token":"","token_type":"bearer","expires_in":1800}"#
            )
            .is_err()
        );
    }
}

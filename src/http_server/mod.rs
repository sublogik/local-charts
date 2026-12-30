//! What the app's local servers (MCP, the push API and the phone link) share: accepting connections with bounds
//! on what a client may send before a request exists, and token buckets.
//!
//! Connections are accepted here rather than by `axum::serve`, which offers no such bounds:
//! [`serve_with`] caps the number of headers, their size, the time a client may take to send them,
//! and the number of open connections.

mod bucket;

pub use bucket::{TokenBucket, retry_after_secs};

use crate::model::mcp::Peer;
use axum::Router;
use local_charts_market_core::lock::lock;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Where a request came from, put in its extensions by [`serve_with`] for the bearer check. The
/// TCP peer (and whether that is this machine), not anything the request says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerAddr(pub Peer);

/// Closes the connection a request came on without answering it, put in its extensions by
/// [`serve_admitting`]. A handler that has cancelled it never returns.
#[derive(Clone, Debug)]
pub struct HangUp(CancellationToken);

impl HangUp {
    /// Ends the connection. Never returns, so nothing can be sent after it.
    pub async fn now(self) -> std::convert::Infallible {
        self.0.cancel();
        std::future::pending().await
    }
}

/// Headers a request may carry. Real clients send under a dozen.
pub const MAX_HEADERS: usize = 64;
/// Bytes of request line and headers together; a larger request is answered 431.
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Bytes hyper may buffer while reading a request's head. Above [`MAX_HEADER_BYTES`] so that
/// limit is the one that answers, and the hard bound on a head that never ends.
const MAX_READ_BUFFER: usize = 32 * 1024;
/// How long a client may take to send a request's headers, which also bounds how long an idle
/// keep-alive connection is kept for.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections open at once. More are closed as they arrive. A client needs one or two.
pub const MAX_CONNECTIONS: usize = 128;
/// How long a client may take to finish the TLS handshake. It holds a connection slot meanwhile,
/// so without a bound a client that connects and says nothing would occupy one for good.
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a connection the server is done with stays open for the client to finish sending. It holds
/// its slot meanwhile.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Limits [`serve`] puts on a connection. A struct so tests can shorten the timeout.
#[derive(Clone, Copy, Debug)]
pub struct ConnectionLimits {
    pub max_headers: usize,
    pub max_header_bytes: usize,
    pub header_read_timeout: Duration,
    pub max_connections: usize,
    pub tls_handshake_timeout: Duration,
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        Self {
            max_headers: MAX_HEADERS,
            max_header_bytes: MAX_HEADER_BYTES,
            header_read_timeout: HEADER_READ_TIMEOUT,
            max_connections: MAX_CONNECTIONS,
            tls_handshake_timeout: TLS_HANDSHAKE_TIMEOUT,
        }
    }
}

/// Serves `app` on `listener` until `cancel` fires, then drops every open connection.
///
/// HTTP/1 only. Each connection is its own task holding one of `max_connections` permits; a
/// connection that arrives with none free is closed at once. Dropping this future (or cancelling)
/// stops accepting and ends every connection task.
#[cfg(test)]
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: Router,
    limits: ConnectionLimits,
    cancel: CancellationToken,
) {
    serve_with(listener, app, limits, None, cancel).await;
}

/// [`serve`], with every connection wrapped in TLS first when `tls` is given. A client that does
/// not finish the handshake within `limits.tls_handshake_timeout` is dropped, and its slot freed.
pub async fn serve_with(
    listener: tokio::net::TcpListener,
    app: Router,
    limits: ConnectionLimits,
    tls: Option<tokio_rustls::TlsAcceptor>,
    cancel: CancellationToken,
) {
    serve_admitting(listener, app, limits, tls, |_, _| Some(()), cancel).await;
}

/// [`serve_with`], where `admit` says of each connection, before anything is read from it, whether it
/// is served at all; the token it is given ends that connection. What it returns is held until the
/// connection ends or is upgraded, so it can count the connections that have not signed in, and is in
/// the extensions of each request. An upgraded connection belongs to whoever upgraded it: neither
/// token ends it.
pub async fn serve_admitting<G: Clone + Send + Sync + 'static>(
    listener: tokio::net::TcpListener,
    app: Router,
    limits: ConnectionLimits,
    tls: Option<tokio_rustls::TlsAcceptor>,
    admit: impl Fn(Peer, &CancellationToken) -> Option<G>,
    cancel: CancellationToken,
) {
    let permits = Arc::new(tokio::sync::Semaphore::new(limits.max_connections));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let accepted = tokio::select! {
            () = cancel.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        // Reap finished connections so the set does not grow with every request.
        while connections.try_join_next().is_some() {}
        let stream = match accepted {
            Ok((stream, peer)) => {
                // Local when loopback or the very address the connection arrived on; if that
                // cannot be read, only loopback is.
                let peer = match stream.local_addr() {
                    Ok(own) => Peer::of_connection(peer.ip(), own.ip()),
                    Err(_) => Peer::from_ip(peer.ip()),
                };
                (stream, peer)
            }
            Err(_) => {
                // Out of descriptors or a connection reset before accept: not fatal. Back off
                // briefly so a persistent error does not spin.
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let (stream, peer) = stream;
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let cancel = cancel.child_token();
        let Some(admitted) = admit(peer, &cancel) else {
            drop(stream);
            continue;
        };
        let _ = stream.set_nodelay(true);
        let app = app.clone();
        let tls = tls.clone();
        connections.spawn(async move {
            let _permit = permit;
            match tls {
                None => serve_connection(stream, peer, admitted, app, limits, cancel).await,
                Some(acceptor) => {
                    let handshake =
                        tokio::time::timeout(limits.tls_handshake_timeout, acceptor.accept(stream));
                    let stream = tokio::select! {
                        () = cancel.cancelled() => return,
                        handshake = handshake => match handshake {
                            Ok(Ok(stream)) => stream,
                            // A failed or stalled handshake sends nothing back: not even an
                            // HTTP error, which a plain-text client would otherwise get to read.
                            _ => return,
                        },
                    };
                    serve_connection(stream, peer, admitted, app, limits, cancel).await;
                }
            }
        });
    }
    connections.shutdown().await;
}

async fn serve_connection<S, G>(
    stream: S,
    peer: Peer,
    admitted: G,
    app: Router,
    limits: ConnectionLimits,
    cancel: CancellationToken,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    G: Clone + Send + Sync + 'static,
{
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tower::Service;

    let hang_up = HangUp(cancel.clone());
    // Borrow the admission guard. Hyper drops its service before the socket has
    // finished closing, and that socket still occupies a connection slot.
    let service = hyper::service::service_fn(|request: axum::http::Request<_>| {
        let mut request = request.map(axum::body::Body::new);
        // Set here, over anything a client could have put in the request's extensions (it cannot:
        // they are not part of HTTP), so the bearer check reads the real socket peer.
        request.extensions_mut().insert(PeerAddr(peer));
        request.extensions_mut().insert(hang_up.clone());
        request.extensions_mut().insert(admitted.clone());
        app.clone().call(request)
    });
    let mut builder = hyper::server::conn::http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(limits.header_read_timeout)
        .max_headers(limits.max_headers)
        .max_header_size(limits.max_header_bytes)
        .max_buf_size(MAX_READ_BUFFER);
    let stream = Shared::new(stream);
    let connection = builder
        .serve_connection(TokioIo::new(stream.clone()), service)
        .with_upgrades();
    let serve = async {
        let ended = connection.await;
        // A client that sent nothing for too long is not waited for again, and an upgraded
        // connection belongs to whoever upgraded it.
        if !ended.is_err_and(|error| error.is_timeout())
            && let Some(stream) = stream.into_last()
        {
            close_gently(stream).await;
        }
    };
    tokio::select! {
        () = serve => {}
        () = cancel.cancelled() => {}
    }
}

/// A connection's stream, which the server keeps a hand on while hyper serves it: hyper drops its own
/// on an error, and moves it into an upgrade.
struct Shared<S>(Arc<std::sync::Mutex<S>>);

impl<S> Shared<S> {
    fn new(stream: S) -> Self {
        Self(Arc::new(std::sync::Mutex::new(stream)))
    }

    /// The stream, if nobody else holds it any more.
    fn into_last(self) -> Option<S> {
        let stream = Arc::into_inner(self.0)?;
        Some(
            stream
                .into_inner()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

impl<S> Clone for Shared<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Shared<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *lock(&self.0)).poll_read(cx, buf)
    }
}

impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Shared<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut *lock(&self.0)).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut *lock(&self.0)).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        lock(&self.0).is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *lock(&self.0)).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut *lock(&self.0)).poll_shutdown(cx)
    }
}

/// Says that nothing more follows, then reads and drops what the client still sends until it closes
/// too, for at most [`CLOSE_TIMEOUT`]. A request can be refused before its body arrived; closing the
/// socket on bytes nobody read resets the connection, and the client then loses the answer.
async fn close_gently<S>(mut stream: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, async {
        stream.shutdown().await?;
        let mut unread = [0u8; 4096];
        while stream.read(&mut unread).await? > 0 {}
        std::io::Result::Ok(())
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(flavor = "current_thread")]
    async fn admission_lasts_until_the_connection_finishes_closing() {
        let (mut client, stream) = tokio::io::duplex(1024);
        let admission = Arc::new(());
        let held = Arc::downgrade(&admission);
        let serving = serve_connection(
            stream,
            Peer::from_ip(std::net::Ipv4Addr::LOCALHOST.into()),
            admission,
            Router::new(),
            ConnectionLimits::default(),
            CancellationToken::new(),
        );
        tokio::pin!(serving);
        client.write_all(b"GET / HTTP/1.0\r\n\r\n").await.unwrap();
        let mut response = Vec::new();
        tokio::select! {
            done = client.read_to_end(&mut response) => { done.unwrap(); }
            () = &mut serving => panic!("the server did not wait for the client to finish"),
        }
        assert!(!response.is_empty());
        assert!(held.upgrade().is_some(), "released admission during close");
        client.shutdown().await.unwrap();
        serving.await;
        assert!(held.upgrade().is_none());
    }
}

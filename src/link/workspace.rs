//! Optional workspace channel on the same paired TLS WebSocket as the charts.
//! Only a hello preferring version 2 enables it, and only with a host installed.
//! Text is still the chart protocol. A binary message has a big-endian u32
//! byte offset, a last flag (0 or 1), then bytes of one JSON document. A
//! requested listing may arrive as DVZ1 followed by one zlib stream. Every
//! non-final message fills MAX_MESSAGE. One request at a time, including its
//! answer. A disconnect before the last piece discards the entire document.

use super::roster::Close;
use super::wire::MAX_MESSAGE;
use std::io::{self, Write};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Bytes;

pub(super) const VERSION: u32 = 2;
const HEADER: usize = 5;
const PIECE: usize = MAX_MESSAGE - HEADER;
// Enough for a 1 MiB record plus base64 and its envelope, or a batch of edits.
const MAX_REQUEST: usize = 2 * 1024 * 1024;

/// Only the host has access to the workspace. The phone's identity comes from
/// the door. No document path, device selection or pairing operation on the wire.
pub(crate) trait Workspace: Send + Sync {
    /// Called on a blocking worker. An error leaves the reply incomplete.
    fn exchange(&self, phone: &str, request: &[u8], reply: &mut dyn Write) -> io::Result<()>;

    /// Also reconciled on installation and on retrying a failed roster save.
    fn retain_phones(&self, paired: &[String]) -> io::Result<()>;
}

pub(super) struct Channel {
    service: Arc<dyn Workspace>,
    phone: String,
    request: Vec<u8>,
    until: Option<Instant>,
    reply: Option<mpsc::Receiver<Bytes>>,
}

impl Channel {
    pub(super) fn new(service: Arc<dyn Workspace>, phone: String) -> Self {
        Self {
            service,
            phone,
            request: Vec::new(),
            until: None,
            reply: None,
        }
    }

    pub(super) fn starting(&self) -> bool {
        self.request.is_empty()
    }

    pub(super) fn receive(&mut self, bytes: &[u8], now: Instant) -> Result<(), Close> {
        // Both the last byte and the timeout can be ready at once.
        if self.until.is_some_and(|until| now >= until) {
            return Err(Close::Slow);
        }
        if self.reply.is_some() || !(HEADER + 1..=MAX_MESSAGE).contains(&bytes.len()) {
            return Err(Close::Foreign);
        }
        let (header, body) = bytes.split_at(HEADER);
        let offset = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        if offset != self.request.len()
            || offset + body.len() > MAX_REQUEST
            || !matches!((header[4], body.len()), (0, PIECE) | (1, _))
        {
            return Err(Close::Foreign);
        }
        if self.starting() {
            self.until = Some(now + Duration::from_secs(30));
        }
        self.request.extend_from_slice(body);
        if header[4] == 1 {
            let request = std::mem::take(&mut self.request);
            self.until = None;
            let phone = self.phone.clone();
            let service = self.service.clone();
            // Never hold a database lock while waiting for a slow reader.
            let (tx, rx) = mpsc::channel(2);
            self.reply = Some(rx);
            tokio::task::spawn_blocking(move || {
                let mut reply = Reply::new(tx);
                if service.exchange(&phone, &request, &mut reply).is_ok() {
                    let _ = reply.send(true);
                }
            });
        }
        Ok(())
    }

    async fn next(&mut self) -> Result<Bytes, Close> {
        if let Some(rx) = &mut self.reply {
            let bytes = rx.recv().await.ok_or(Close::Leaving)?;
            if bytes[4] == 1 {
                self.reply = None;
            }
            return Ok(bytes);
        }
        if let Some(until) = self.until {
            tokio::time::sleep_until(until).await;
            return Err(Close::Slow);
        }
        std::future::pending().await
    }
}

pub(super) async fn next(channel: &mut Option<Channel>) -> Result<Bytes, Close> {
    match channel {
        Some(channel) => channel.next().await,
        None => std::future::pending().await,
    }
}

/// Stream a listing instead of making a second, base64-sized copy of it.
struct Reply {
    tx: mpsc::Sender<Bytes>,
    offset: u32,
    data: Vec<u8>,
}

impl Reply {
    fn new(tx: mpsc::Sender<Bytes>) -> Self {
        Self {
            tx,
            offset: 0,
            data: vec![0; HEADER],
        }
    }

    fn send(&mut self, last: bool) -> io::Result<()> {
        self.data[..4].copy_from_slice(&self.offset.to_be_bytes());
        self.data[4] = u8::from(last);
        self.offset += (self.data.len() - HEADER) as u32;
        self.tx
            .blocking_send(std::mem::replace(&mut self.data, vec![0; HEADER]).into())
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

impl Write for Reply {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.data.len() == MAX_MESSAGE {
            self.send(false)?;
        }
        let n = bytes.len().min(MAX_MESSAGE - self.data.len());
        self.data.extend_from_slice(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

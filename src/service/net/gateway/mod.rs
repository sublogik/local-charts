//! Compatibility with the numeric HistoricalDataEnd dates emitted by IB Gateway 228.
//! ibapi 6.2 understands the bars, but aborts the *entire live subscription* on this
//! metadata frame. Translate only numeric window bounds into its UTC rendering at
//! the connector boundary. Remove once upstream accepts both forms of the footer.

use ibapi::client::blocking::BlockingStream;
use prost::Message;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use time::{Date, Month, OffsetDateTime};

#[cfg(test)]
mod tests;

const HISTORICAL_END: [u8; 4] = (200_i32 + 108).to_be_bytes();
const MAX_FRAME: usize = 0x00ff_ffff; // ibapi's inbound limit

#[derive(Clone, PartialEq, Message)]
struct Window {
    #[prost(int32, optional, tag = "1")]
    request: Option<i32>,
    #[prost(string, optional, tag = "2")]
    start: Option<String>,
    #[prost(string, optional, tag = "3")]
    end: Option<String>,
}

fn utc(value: &str) -> Option<String> {
    if !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let when = match value.len() {
        8 => Date::from_calendar_date(
            value[..4].parse().ok()?,
            Month::try_from(value[4..6].parse::<u8>().ok()?).ok()?,
            value[6..].parse().ok()?,
        )
        .ok()?
        .midnight()
        .assume_utc(),
        9..=11 => OffsetDateTime::from_unix_timestamp(value.parse().ok()?).ok()?,
        _ => return None,
    };
    let (y, m, d) = when.to_calendar_date();
    let (hh, mm, ss) = when.to_hms();
    Some(format!(
        "{y:04}{:02}{d:02}-{hh:02}:{mm:02}:{ss:02}",
        m as u8
    ))
}

fn normalize_footer(packet: &mut Vec<u8>) {
    if packet.get(4..8) != Some(&HISTORICAL_END[..]) {
        return;
    }
    let Ok(mut window) = Window::decode(&packet[8..]) else {
        return;
    };
    let mut changed = false;
    for bound in [&mut window.start, &mut window.end].into_iter().flatten() {
        if let Some(date) = utc(bound) {
            *bound = date;
            changed = true;
        }
    }
    if changed {
        let size = (4 + window.encoded_len()) as u32;
        packet.clear();
        packet.extend_from_slice(&size.to_be_bytes());
        packet.extend_from_slice(&HISTORICAL_END);
        packet.extend(window.encode_to_vec());
    }
}

pub(in crate::service) fn open(address: &str) -> io::Result<impl BlockingStream + use<>> {
    super::stock_activity::gateway();
    // Windows can spend seconds retrying each unused local TWS port before
    // trying Gateway. Only shorten the TCP handshake on this machine.
    let socket = match address.parse::<std::net::SocketAddr>() {
        Ok(target) if target.ip().is_loopback() => {
            TcpStream::connect_timeout(&target, Duration::from_millis(350))?
        }
        _ => TcpStream::connect(address)?,
    };
    socket.set_nodelay(true)?;
    Ok(Framed::new(socket))
}

// ibapi clones its stream for the writer and shutdown handles. Only the reader
// accumulates input. A timeout partway through a frame must preserve its prefix.
struct Framed<S> {
    inner: S,
    stopped: Arc<AtomicBool>,
    packet: Vec<u8>,
    read: usize,
    sent: usize,
}

impl<S> Framed<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            stopped: Arc::new(AtomicBool::new(false)),
            packet: Vec::new(),
            read: 0,
            sent: 0,
        }
    }
}

impl<S: Read> Framed<S> {
    fn fill_to(&mut self, end: usize) -> io::Result<()> {
        if self.read >= end {
            return Ok(());
        }
        self.packet.resize(end, 0);
        while self.read < end {
            if self.stopped.load(Ordering::Acquire) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let n = self.inner.read(&mut self.packet[self.read..end])?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.read += n;
        }
        Ok(())
    }
}

impl<S: Read> Read for Framed<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.stopped.load(Ordering::Acquire) {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if self.sent == 0 {
            self.fill_to(4)?;
            let size = u32::from_be_bytes(self.packet[..4].try_into().unwrap()) as usize;
            if !(4..=MAX_FRAME).contains(&size) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid Gateway frame length",
                ));
            }
            self.fill_to(4 + size)?;
            normalize_footer(&mut self.packet);
        }
        let n = out.len().min(self.packet.len() - self.sent);
        out[..n].copy_from_slice(&self.packet[self.sent..self.sent + n]);
        self.sent += n;
        if self.sent == self.packet.len() {
            self.sent = 0;
            self.read = 0;
        }
        Ok(n)
    }
}

impl<S: Write> Write for Framed<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.inner.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<S: BlockingStream> BlockingStream for Framed<S> {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            stopped: self.stopped.clone(),
            ..Self::new(self.inner.try_clone()?)
        })
    }
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(timeout)
    }
    fn shutdown(&self) -> io::Result<()> {
        // Even if Windows has more frames buffered on the other handle, stop at
        // the next read. A busy stream may otherwise never reach a read timeout.
        self.stopped.store(true, Ordering::Release);
        self.inner.shutdown()
    }
}

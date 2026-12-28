//! Optional public notification channel. Only a newer stable version can wake the
//! existing GitHub checker. No URLs, installers, profile fields or tokens cross it.
use super::{VERSION, stable_is_newer};
use crate::service::{net::ws, notify::Notify};
use local_charts_market::venue::socket::Keepalive;
use local_charts_market_core::lock::lock;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::Message;

const HOST: &str = "local-charts-updates.sublogik.workers.dev";
const URL: &str = "wss://local-charts-updates.sublogik.workers.dev/v1/windows/stable";

/// A single slot across reconnects. A duplicate initial message is a no-op.
#[derive(Default)]
struct Channel {
    stop: AtomicBool,
    connected: AtomicBool,
    unread: AtomicBool,
    latest: Mutex<Option<String>>,
}

impl Channel {
    fn offer(&self, version: &str, current: &str) -> bool {
        if self.stop.load(Ordering::Acquire) || version.len() > 17 {
            return false;
        }
        let mut slot = lock(&self.latest);
        if stable_is_newer(version, slot.as_deref().unwrap_or(current)) != Ok(true) {
            return false;
        }
        *slot = Some(version.to_owned());
        self.unread.store(true, Ordering::Release);
        true
    }

    fn serve(&self, notify: &Notify) {
        let Ok((mut socket, route)) = ws::connect(URL, HOST, 443) else {
            return;
        };
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        socket.set_config(|config| {
            config.max_message_size = Some(64);
            config.max_frame_size = Some(125);
        });
        let mut health = ws::Health::new(Duration::MAX, Keepalive::Frame, route);
        self.connected.store(true, Ordering::Release);
        notify.notify();
        while !self.stop.load(Ordering::Acquire) {
            match health.read(&mut socket) {
                Ok(Some(Message::Text(text))) => {
                    if self.offer(text.as_str(), VERSION) {
                        notify.notify();
                    }
                }
                Ok(None | Some(Message::Ping(_) | Message::Pong(_))) => {}
                _ => break,
            }
        }
        self.connected.store(false, Ordering::Release);
        if !self.stop.load(Ordering::Acquire) {
            notify.notify();
        }
        let _ = socket.close(None);
    }
}

/// The socket never runs on the scheduler or a chart worker. Dropping the
/// last desktop disables reconnects without blocking the UI on a read timeout.
pub(crate) struct Listener {
    channel: Arc<Channel>,
    worker: Option<thread::Thread>,
}

impl Listener {
    pub(crate) fn start(notify: Notify) -> Self {
        let channel = Arc::new(Channel::default());
        let shared = channel.clone();
        let worker = thread::Builder::new()
            .name("release-notices".into())
            .spawn(move || {
                let mut delay = 5;
                while !shared.stop.load(Ordering::Acquire) {
                    let start = Instant::now();
                    shared.serve(&notify);
                    if shared.stop.load(Ordering::Acquire) {
                        break;
                    }
                    if start.elapsed() >= Duration::from_secs(60) {
                        delay = 5;
                    }
                    let jitter = crate::clock::now_ms().rem_euclid(3000) as u64;
                    thread::park_timeout(Duration::from_millis(delay * 1000 + jitter));
                    delay = (delay * 2).min(300);
                }
            })
            .ok()
            .map(|handle| handle.thread().clone());
        Self { channel, worker }
    }

    pub(crate) fn connected(&self) -> bool {
        self.channel.connected.load(Ordering::Acquire)
    }

    pub(crate) fn take(&self) -> Option<String> {
        if !self.channel.unread.swap(false, Ordering::AcqRel) {
            return None;
        }
        lock(&self.channel.latest).clone()
    }

    #[cfg(test)]
    pub(crate) fn sample(version: &str) -> Self {
        let channel = Arc::new(Channel::default());
        assert!(channel.offer(version, "1.0.0"));
        Self {
            channel,
            worker: None,
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.channel.stop.store(true, Ordering::Release);
        if let Some(thread) = &self.worker {
            thread.unpark();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Manual release smoke test. This opens a read-only connection to the
    /// same public host used by the optional Live cadence.
    #[test]
    #[ignore = "contacts the public release notification service"]
    fn public_notice_uses_the_desktop_route_and_matches_the_announced_release() {
        let expected = std::env::var("LOCAL_CHARTS_ANNOUNCED_VERSION")
            .expect("set LOCAL_CHARTS_ANNOUNCED_VERSION to the public stable version");
        let (mut socket, route) = ws::connect(URL, HOST, 443).expect("notice connection");
        let mut health = ws::Health::new(Duration::MAX, Keepalive::Frame, route);
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until {
            if let Some(Message::Text(version)) = health.read(&mut socket).expect("public notice") {
                assert!(Channel::default().offer(version.as_str(), "0.0.0"));
                assert_eq!(version.as_str(), expected);
                let _ = socket.close(None);
                return;
            }
        }
        panic!("missing initial release notice");
    }

    #[test]
    fn only_newer_stable_versions_survive_reconnect_and_shutdown() {
        let channel = Channel::default();
        for bad in [
            "1.7.0",
            "1.6.9",
            "v1.8.0",
            "1.8.0-rc.1",
            "1.08.0",
            "1.8.0\n",
            "65536.0.0",
            "https://example.test/setup.exe",
            "{\"url\":\"1.8.0\"}",
        ] {
            assert!(!channel.offer(bad, "1.7.0"), "{bad}");
        }
        assert!(channel.offer("1.8.0", "1.8.0-rc.1"));
        assert!(!channel.offer("1.8.0", "1.8.0-rc.1"));
        assert!(channel.offer("1.10.0", "1.8.0-rc.1"));
        assert!(!channel.offer("1.9.0", "1.8.0-rc.1"));
        channel.stop.store(true, Ordering::Release);
        assert!(!channel.offer("1.11.0", "1.8.0-rc.1"));
        assert_eq!(lock(&channel.latest).as_deref(), Some("1.10.0"));
    }
}

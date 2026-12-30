use super::*;
use std::io::{Cursor, ErrorKind};

fn frame(id: [u8; 4], body: &[u8]) -> Vec<u8> {
    let mut packet = (4 + body.len() as u32).to_be_bytes().to_vec();
    packet.extend(id);
    packet.extend(body);
    packet
}

#[test]
fn converts_only_numeric_window_footers_and_keeps_adjacent_packets_intact() {
    let window = Window {
        request: Some(104),
        start: Some("1797559200".into()),
        end: Some("20261224".into()),
    };
    let bytes = window.encode_to_vec();
    let data = frame(217_i32.to_be_bytes(), &bytes);
    let end = frame(HISTORICAL_END, &bytes);
    let done = frame(
        HISTORICAL_END,
        &Window {
            request: Some(104),
            start: Some("20261218-02:00:00".into()),
            end: Some("20261224-00:00:00".into()),
        }
        .encode_to_vec(),
    );
    let mut stream = Framed::new(Cursor::new([&data[..], &end, &done, &data].concat()));
    let expected = [&data[..], &done, &done, &data].concat();
    let mut actual = vec![0; expected.len()];
    for chunk in actual.chunks_mut(3) {
        stream.read_exact(chunk).unwrap();
    }
    assert_eq!(actual, expected);
    assert!(utc("20261232").is_none());
    assert!(utc("20261223 12:34:56 US/Eastern").is_none());
}

#[test]
fn a_timeout_in_the_body_preserves_the_frame() {
    let packet = frame(217_i32.to_be_bytes(), b"still here");
    struct Slow(Cursor<Vec<u8>>, bool);
    impl Read for Slow {
        fn read(&mut self, dest: &mut [u8]) -> io::Result<usize> {
            if !self.1 && self.0.position() > 4 {
                self.1 = true;
                return Err(ErrorKind::TimedOut.into());
            }
            let n = dest.len().min(3);
            self.0.read(&mut dest[..n])
        }
    }
    let mut stream = Framed::new(Slow(Cursor::new(packet.clone()), false));
    let mut data = vec![0; packet.len()];
    assert_eq!(
        stream.read(&mut data).unwrap_err().kind(),
        ErrorKind::TimedOut
    );
    stream.read_exact(&mut data).unwrap();
    assert_eq!(data, packet);
}

#[test]
fn shutdown_on_a_sibling_interrupts_even_a_buffered_read() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let mut reader = Framed::new(stream);
    let stop = BlockingStream::try_clone(&reader).unwrap();
    peer.write_all(&frame([0, 0, 0, 1], b"queued bytes"))
        .unwrap();
    reader.read_exact(&mut [0; 4]).unwrap();
    stop.shutdown().unwrap();
    assert_eq!(
        reader.read(&mut [0; 8]).unwrap_err().kind(),
        ErrorKind::ConnectionAborted
    );
}

#[test]
fn tests_never_reach_a_real_gateway_unasked() {
    if std::env::var_os("LOCAL_CHARTS_TEST_REAL_GATEWAY").is_some() {
        return;
    }
    for port in [7496, 7497, 4001, 4002] {
        let refused = open(&format!("127.0.0.1:{port}")).err().map(|e| e.kind());
        assert_eq!(
            refused,
            Some(std::io::ErrorKind::ConnectionRefused),
            "{port}"
        );
    }
}

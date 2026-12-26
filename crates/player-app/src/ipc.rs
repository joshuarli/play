use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use player_core::eprintln;

use crate::value::{format_json, parse_json, NativeValue};

/// The longest command line a client can send, without its newline.
const MAX_LINE_BYTES: usize = 1024 * 1024;

pub struct IpcServer {
    listener: UnixListener,
    client: Option<Client>,
}

struct Client {
    stream: UnixStream,
    /// The start of a line whose newline has not arrived.
    buffer: Vec<u8>,
    /// The current line passed the limit; its bytes are dropped until its newline.
    discarding: bool,
    outbound: Vec<u8>,
}

impl IpcServer {
    pub fn bind(path: &Path) -> Result<Self, String> {
        let listener = UnixListener::bind(path)
            .map_err(|error| format!("cannot bind IPC socket {}: {error}", path.display()))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("cannot make IPC socket nonblocking: {error}"))?;
        Ok(IpcServer { listener, client: None })
    }

    pub fn poll(&mut self) -> Vec<NativeValue> {
        self.accept();
        let mut messages = Vec::new();
        let Some(client) = self.client.as_mut() else {
            return messages;
        };
        let mut chunk = [0u8; 8192];
        let mut oversized = 0;
        let mut disconnected = false;
        loop {
            match client.stream.read(&mut chunk) {
                Ok(0) => {
                    disconnected = true;
                    break;
                }
                Ok(count) => oversized += client.receive(&chunk[..count], &mut messages),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.client = None;
            return messages;
        }
        client.flush();
        for _ in 0..oversized {
            self.send(&reply(0, Err("command line too long".to_owned())));
        }
        messages
    }

    fn accept(&mut self) {
        if self.client.is_some() {
            return;
        }
        match self.listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(true);
                self.client = Some(Client {
                    stream,
                    buffer: Vec::new(),
                    discarding: false,
                    outbound: Vec::new(),
                });
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(_) => {}
        }
    }

    pub fn send(&mut self, value: &NativeValue) {
        let Some(client) = self.client.as_mut() else {
            return;
        };
        let mut text = match format_json(value) {
            Ok(text) => text,
            Err(_) => {
                eprintln!("player: dropped an IPC message that has no JSON form");
                return;
            }
        };
        text.push('\n');
        client.outbound.extend_from_slice(text.as_bytes());
        client.flush();
        if client.outbound.len() > 8 * 1024 * 1024 {
            self.client = None;
        }
    }
}

impl Client {
    /// Adds the message of every line that `bytes` completes, and returns how many lines passed the limit.
    fn receive(&mut self, bytes: &[u8], messages: &mut Vec<NativeValue>) -> usize {
        let mut oversized = 0;
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let text = part.strip_suffix(b"\n").unwrap_or(part);
            if !self.discarding {
                if self.buffer.len() + text.len() > MAX_LINE_BYTES {
                    self.discarding = true;
                    self.buffer = Vec::new();
                    oversized += 1;
                } else {
                    self.buffer.extend_from_slice(text);
                }
            }
            if text.len() < part.len() {
                if !self.discarding {
                    messages.extend(parse_line(&self.buffer));
                }
                self.discarding = false;
                self.buffer.clear();
            }
        }
        oversized
    }

    fn flush(&mut self) {
        while !self.outbound.is_empty() {
            match self.stream.write(&self.outbound) {
                Ok(0) => {
                    self.outbound.clear();
                    break;
                }
                Ok(count) => {
                    self.outbound.drain(..count);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.outbound.clear();
                    break;
                }
            }
        }
    }
}

fn parse_line(line: &[u8]) -> Option<NativeValue> {
    let text = std::str::from_utf8(line).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    Some(parse_json(text).unwrap_or_else(|_| {
        NativeValue::Map(vec![("invalid".to_owned(), NativeValue::String(text.to_owned()))])
    }))
}

pub fn reply(request_id: i64, result: Result<NativeValue, String>) -> NativeValue {
    let mut fields = Vec::new();
    match result {
        Ok(data) => {
            fields.push(("error".to_owned(), NativeValue::String("success".to_owned())));
            if !matches!(data, NativeValue::None) {
                fields.push(("data".to_owned(), data));
            }
        }
        Err(message) => {
            fields.push(("error".to_owned(), NativeValue::String(message)));
        }
    }
    fields.push(("request_id".to_owned(), NativeValue::Int(request_id)));
    NativeValue::Map(fields)
}

pub fn event(name: &str, fields: Vec<(String, NativeValue)>) -> NativeValue {
    let mut map = vec![("event".to_owned(), NativeValue::String(name.to_owned()))];
    map.extend(fields);
    NativeValue::Map(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.work/tmp");
            std::fs::create_dir_all(&root).unwrap();
            let path = root.join(format!("ipc-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn socket(&self) -> PathBuf { self.0.join("socket") }
    }
    impl Drop for Directory {
        fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
    }

    #[test]
    fn occupied_paths_survive_failed_binding() {
        let dir = Directory::new();
        let path = dir.socket();
        std::fs::write(&path, b"keep").unwrap();
        assert!(IpcServer::bind(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        std::fs::remove_file(&path).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        assert!(IpcServer::bind(&path).is_err());
        assert!(UnixStream::connect(&path).is_ok());
        drop(listener);
        assert!(IpcServer::bind(&path).is_err(), "stale sockets require explicit removal");
    }

    #[test]
    fn cleanup_preserves_replacement_entries() {
        let dir = Directory::new();
        let path = dir.socket();
        let server = IpcServer::bind(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        drop(server);
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        std::fs::remove_file(&path).unwrap();
        let server = IpcServer::bind(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        drop(server);
        assert!(UnixStream::connect(&path).is_ok());
        drop(replacement);
    }

    #[test]
    fn close_leaves_the_socket_entry_and_binding_rejects_symlinks() {
        let dir = Directory::new();
        let path = dir.socket();
        drop(IpcServer::bind(&path).unwrap());
        assert!(path.exists());
        assert!(UnixStream::connect(&path).is_err());
        std::fs::remove_file(&path).unwrap();
        let target = dir.0.join("target");
        std::fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(IpcServer::bind(&path).is_err());
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
        assert!(IpcServer::bind(&dir.0.join("missing/socket")).is_err());
    }
    fn poll_until(server: &mut IpcServer, count: usize) -> Vec<NativeValue> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut messages = Vec::new();
        while messages.len() < count && std::time::Instant::now() < deadline {
            messages.extend(server.poll());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        messages
    }

    fn command(name: &str) -> NativeValue {
        NativeValue::Map(vec![(
            "command".to_owned(),
            NativeValue::Array(vec![NativeValue::String(name.to_owned())]),
        )])
    }

    #[test]
    fn malformed_lines_are_marked_or_skipped_and_do_not_hide_valid_ones() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        client
            .write_all(b"{\"command\":[\"a\"]}\nnot json\n\xff\xfe\n\n   \n{\"command\":[\"b\"]}\n")
            .unwrap();
        let messages = poll_until(&mut server, 3);
        assert_eq!(
            messages,
            vec![
                command("a"),
                NativeValue::Map(vec![(
                    "invalid".to_owned(),
                    NativeValue::String("not json".to_owned())
                )]),
                command("b"),
            ]
        );
    }

    #[test]
    fn a_line_split_across_polls_is_delivered_once_complete() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        client.write_all(b"{\"command\":[\"a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(server.poll().is_empty());
        client.write_all(b"\"]}\n").unwrap();
        assert_eq!(poll_until(&mut server, 1), vec![command("a")]);
    }

    /// Writes from another thread, since a large message fills the socket until the server reads it.
    fn write_in_background(client: &UnixStream, bytes: Vec<u8>) -> std::thread::JoinHandle<()> {
        let mut client = client.try_clone().unwrap();
        std::thread::spawn(move || client.write_all(&bytes).unwrap())
    }

    #[test]
    fn an_oversized_line_is_discarded_with_an_error_and_later_lines_are_answered() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        let mut bytes = vec![b'x'; 3 * 1024 * 1024];
        bytes.extend_from_slice(b"\n{\"command\":[\"b\"]}\n");
        let writer = write_in_background(&client, bytes);
        assert_eq!(poll_until(&mut server, 1), vec![command("b")]);
        writer.join().unwrap();
        server.send(&reply(7, Ok(NativeValue::None)));
        assert_eq!(read_line(&mut client), "{\"error\":\"command line too long\",\"request_id\":0}\n");
        assert_eq!(read_line(&mut client), "{\"error\":\"success\",\"request_id\":7}\n");
    }

    #[test]
    fn an_unterminated_line_is_answered_and_not_kept() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        let writer = write_in_background(&client, vec![b'x'; 8 * 1024 * 1024]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !writer.is_finished() && std::time::Instant::now() < deadline {
            assert!(server.poll().is_empty());
            let held = server.client.as_ref().unwrap().buffer.capacity();
            assert!(held <= 2 * 1024 * 1024, "the server holds {held} bytes of an unterminated line");
        }
        writer.join().unwrap();
        assert_eq!(read_line(&mut client), "{\"error\":\"command line too long\",\"request_id\":0}\n");
    }

    #[test]
    fn a_line_at_the_limit_is_accepted() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let client = UnixStream::connect(dir.socket()).unwrap();
        let name = "a".repeat(1024 * 1024 - "{\"command\":[\"\"]}".len());
        let writer = write_in_background(&client, format!("{{\"command\":[\"{name}\"]}}\n").into_bytes());
        assert_eq!(poll_until(&mut server, 1), vec![command(&name)]);
        writer.join().unwrap();
    }

    #[test]
    fn complete_lines_from_a_client_that_already_closed_are_delivered() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        client.write_all(b"{\"command\":[\"a\"]}\n{\"command\":[\"b").unwrap();
        drop(client);
        assert_eq!(server.poll(), vec![command("a")]);
        assert!(server.client.is_none());
    }

    #[test]
    fn a_closed_client_is_dropped_and_the_next_one_accepted() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut first = UnixStream::connect(dir.socket()).unwrap();
        first.write_all(b"{\"command\":[\"a\"]}\n").unwrap();
        assert_eq!(poll_until(&mut server, 1), vec![command("a")]);
        assert!(server.client.is_some());
        drop(first);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server.client.is_some() && std::time::Instant::now() < deadline {
            server.poll();
        }
        assert!(server.client.is_none());
        let mut second = UnixStream::connect(dir.socket()).unwrap();
        second.write_all(b"{\"command\":[\"b\"]}\n").unwrap();
        assert_eq!(poll_until(&mut server, 1), vec![command("b")]);
    }

    fn read_line(client: &mut UnixStream) -> String {
        client.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while byte[0] != b'\n' {
            client.read_exact(&mut byte).unwrap();
            line.push(byte[0]);
        }
        String::from_utf8(line).unwrap()
    }

    #[test]
    fn replies_and_events_reach_the_client_as_json_lines() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        server.send(&reply(0, Ok(NativeValue::None)));
        let mut client = UnixStream::connect(dir.socket()).unwrap();
        client.write_all(b"{\"command\":[\"a\"]}\n").unwrap();
        assert_eq!(poll_until(&mut server, 1), vec![command("a")]);
        server.send(&reply(3, Ok(NativeValue::Int(5))));
        server.send(&NativeValue::Double(f64::NAN));
        server.send(&reply(4, Ok(NativeValue::None)));
        server.send(&reply(5, Err("property unavailable".to_owned())));
        server.send(&event("pause", vec![("reason".to_owned(), NativeValue::String("user".to_owned()))]));
        assert_eq!(read_line(&mut client), "{\"error\":\"success\",\"data\":5,\"request_id\":3}\n");
        assert_eq!(read_line(&mut client), "{\"error\":\"success\",\"request_id\":4}\n");
        assert_eq!(read_line(&mut client), "{\"error\":\"property unavailable\",\"request_id\":5}\n");
        assert_eq!(read_line(&mut client), "{\"event\":\"pause\",\"reason\":\"user\"}\n");
    }

    #[test]
    fn a_client_that_stops_reading_is_dropped_once_its_backlog_passes_8_mib() {
        let dir = Directory::new();
        let mut server = IpcServer::bind(&dir.socket()).unwrap();
        let mut stalled = UnixStream::connect(dir.socket()).unwrap();
        stalled.write_all(b"{\"command\":[\"a\"]}\n").unwrap();
        assert_eq!(poll_until(&mut server, 1), vec![command("a")]);
        let chunk = NativeValue::String("x".repeat(64 * 1024));
        let mut sent = 0;
        while server.client.is_some() && sent < 1024 {
            server.send(&chunk);
            sent += 1;
        }
        assert!(server.client.is_none(), "a stalled client kept the server buffering");
        assert!((128..1024).contains(&sent), "dropped after {sent} messages of 64 KiB");
        let mut next = UnixStream::connect(dir.socket()).unwrap();
        next.write_all(b"{\"command\":[\"b\"]}\n").unwrap();
        assert_eq!(poll_until(&mut server, 1), vec![command("b")]);
        server.send(&reply(1, Ok(NativeValue::Bool(true))));
        assert_eq!(read_line(&mut next), "{\"error\":\"success\",\"data\":true,\"request_id\":1}\n");
    }
}

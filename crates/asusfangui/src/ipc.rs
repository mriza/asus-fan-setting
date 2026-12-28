//! Bounded newline-delimited JSON IPC types and stdio bridge between the 0%-GPU
//! Host/Tray process and the short-lived GPUI `--ui-window` child process.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Maximum allowed IPC message line length (excluding the trailing `\n`).
pub const MAX_IPC_LINE_BYTES: usize = 16 * 1024;

/// Initial window view requested when launching the GPUI child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InitialView {
    Main,
    Settings,
    Logs,
    Updates,
}

impl InitialView {
    pub fn to_cli_arg(&self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Settings => "settings",
            Self::Logs => "logs",
            Self::Updates => "updates",
        }
    }

    pub fn from_arg(arg: &str) -> Option<Self> {
        match arg {
            "main" => Some(Self::Main),
            "settings" => Some(Self::Settings),
            "logs" => Some(Self::Logs),
            "updates" => Some(Self::Updates),
            _ => None,
        }
    }
}

/// Messages sent from the Host/Tray parent process to the GPUI child process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToUi {
    OpenView { view: InitialView },
    ToggleMainWindow,
    TrayAvailability { available: bool },
    ExternalError { message: String },
    UpdateReady,
    Shutdown,
}

/// Messages sent from the GPUI child process to the Host/Tray parent process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiToHost {
    ReloadSettings,
    RefreshTelemetry,
    PrepareForUpdate,
    QuitApp,
}

/// Parse `--ui-window=<view>` or `--ui-window <view>` from CLI arguments.
/// Returns `None` when the flag is absent (Host mode), or `Some(view)` defaulting
/// to `InitialView::Main` when the flag is present with an unknown or missing value.
pub fn parse_ui_window_arg<I: IntoIterator<Item = String>>(args: I) -> Option<InitialView> {
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        if let Some(value) = arg.strip_prefix("--ui-window=") {
            return Some(InitialView::from_arg(value).unwrap_or(InitialView::Main));
        }
        if arg == "--ui-window" {
            let view = iter
                .next()
                .and_then(|v| InitialView::from_arg(&v))
                .unwrap_or(InitialView::Main);
            return Some(view);
        }
    }
    None
}

/// Serialize `msg` as a single bounded JSON line terminated by `\n` and flush it.
pub fn write_ipc_message<T: Serialize>(writer: &mut dyn Write, msg: &T) -> io::Result<()> {
    let mut bytes =
        serde_json::to_vec(msg).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if bytes.len() > MAX_IPC_LINE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("IPC message exceeds maximum size of {MAX_IPC_LINE_BYTES} bytes"),
        ));
    }
    bytes.push(b'\n');
    writer.write_all(&bytes)?;
    writer.flush()
}

/// Read one UTF-8 line from `reader` without exceeding `max_bytes` bytes in memory.
/// Returns `Ok(None)` on clean EOF and `Err(InvalidData)` on oversized or non-UTF-8 input.
/// On `Err(InvalidData)`, unconsumed bytes remain in `reader`; callers should stop reading.
pub fn read_ipc_line_bounded<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let (done, consume_len) = {
            let chunk = match reader.fill_buf() {
                Ok(data) => data,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            if chunk.is_empty() {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                if buf.len().saturating_add(pos) > max_bytes {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("IPC line exceeds maximum size of {max_bytes} bytes"),
                    ));
                }
                buf.extend_from_slice(&chunk[..pos]);
                (true, pos + 1)
            } else {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("IPC line exceeds maximum size of {max_bytes} bytes"),
                    ));
                }
                buf.extend_from_slice(chunk);
                (false, chunk.len())
            }
        };
        reader.consume(consume_len);
        if done {
            break;
        }
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "IPC line is not valid UTF-8"))
}

struct UpdateReadyState {
    ready: bool,
    disconnected: bool,
}

/// Thread-safe IPC bridge used by the GPUI child process to talk to the Host parent.
pub struct HostIpcBridge {
    writer: Mutex<Box<dyn Write + Send>>,
    rx: Mutex<mpsc::Receiver<HostToUi>>,
    update_ready: Arc<(Mutex<UpdateReadyState>, Condvar)>,
}

impl HostIpcBridge {
    /// Create a bridge wired to the child process's inherited `stdin` and `stdout`.
    pub fn from_stdio() -> Self {
        Self::from_io(io::stdin(), io::stdout())
    }

    /// Create a bridge backed by arbitrary reader/writer streams.
    pub fn from_io<R, W>(reader: R, writer: W) -> Self
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        let update_ready = Arc::new((
            Mutex::new(UpdateReadyState {
                ready: false,
                disconnected: false,
            }),
            Condvar::new(),
        ));
        let ready_for_thread = Arc::clone(&update_ready);

        let spawned = thread::Builder::new()
            .name("asusfan-ui-ipc".to_string())
            .spawn(move || {
                let mut buf_reader = BufReader::new(reader);
                loop {
                    let line = match read_ipc_line_bounded(&mut buf_reader, MAX_IPC_LINE_BYTES) {
                        Ok(Some(line)) => line,
                        Ok(None) => break,
                        Err(err) => {
                            eprintln!("ipc: stopping host reader after error: {err}");
                            break;
                        }
                    };
                    if line.trim().is_empty() {
                        continue;
                    }
                    let msg = match serde_json::from_str::<HostToUi>(&line) {
                        Ok(parsed) => parsed,
                        Err(err) => {
                            eprintln!("ipc: ignoring malformed host message: {err}");
                            continue;
                        }
                    };
                    if matches!(msg, HostToUi::UpdateReady) {
                        let (lock, cvar) = &*ready_for_thread;
                        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                        state.ready = true;
                        cvar.notify_all();
                    }
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
                let (lock, cvar) = &*ready_for_thread;
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                state.disconnected = true;
                cvar.notify_all();
            });

        if spawned.is_err() {
            let (lock, cvar) = &*update_ready;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.disconnected = true;
            cvar.notify_all();
        }

        Self {
            writer: Mutex::new(Box::new(writer)),
            rx: Mutex::new(rx),
            update_ready,
        }
    }

    /// Send a bounded JSON-line message to the Host parent process.
    pub fn send(&self, msg: &UiToHost) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        write_ipc_message(&mut *writer, msg)
    }

    /// Attempt to receive the next queued message from the Host without blocking.
    pub fn try_recv(&self) -> Result<HostToUi, mpsc::TryRecvError> {
        let rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        rx.try_recv()
    }

    /// Block until `HostToUi::UpdateReady` arrives, the IPC stream closes, or `timeout` elapses.
    /// Returns `true` only when `UpdateReady` was received.
    pub fn wait_for_update_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.update_ready;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !state.ready && !state.disconnected {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (next_state, wait_res) = cvar
                .wait_timeout(state, remaining)
                .unwrap_or_else(|e| e.into_inner());
            state = next_state;
            if wait_res.timed_out() {
                break;
            }
        }
        state.ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor, Read, Write};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn parse_ui_window_arg_handles_all_views_and_defaults() {
        assert_eq!(parse_ui_window_arg(Vec::<String>::new()), None);
        assert_eq!(parse_ui_window_arg(vec!["--minimized".to_string()]), None);
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window=main".to_string()]),
            Some(InitialView::Main)
        );
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window=settings".to_string()]),
            Some(InitialView::Settings)
        );
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window=logs".to_string()]),
            Some(InitialView::Logs)
        );
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window=updates".to_string()]),
            Some(InitialView::Updates)
        );
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window".to_string(), "settings".to_string()]),
            Some(InitialView::Settings)
        );
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window=unknown".to_string()]),
            Some(InitialView::Main)
        );
        assert_eq!(
            parse_ui_window_arg(vec!["--ui-window".to_string()]),
            Some(InitialView::Main)
        );
        assert_eq!(InitialView::from_arg("bogus"), None);

        for view in [
            InitialView::Main,
            InitialView::Settings,
            InitialView::Logs,
            InitialView::Updates,
        ] {
            assert_eq!(InitialView::from_arg(view.to_cli_arg()), Some(view));
        }
    }

    #[test]
    fn ipc_roundtrip_host_to_ui_and_ui_to_host() {
        let host_msgs = vec![
            HostToUi::OpenView {
                view: InitialView::Settings,
            },
            HostToUi::ToggleMainWindow,
            HostToUi::TrayAvailability { available: true },
            HostToUi::ExternalError {
                message: "helper failed".to_string(),
            },
            HostToUi::UpdateReady,
            HostToUi::Shutdown,
        ];

        let mut buf = Vec::new();
        for msg in &host_msgs {
            write_ipc_message(&mut buf, msg).expect("serialize HostToUi");
        }
        let mut reader = Cursor::new(buf);
        for expected in &host_msgs {
            let line = read_ipc_line_bounded(&mut reader, MAX_IPC_LINE_BYTES)
                .expect("read line")
                .expect("non-empty line");
            let decoded: HostToUi = serde_json::from_str(&line).expect("deserialize HostToUi");
            assert_eq!(&decoded, expected);
        }
        assert_eq!(
            read_ipc_line_bounded(&mut reader, MAX_IPC_LINE_BYTES).expect("eof"),
            None
        );

        let ui_msgs = vec![
            UiToHost::ReloadSettings,
            UiToHost::RefreshTelemetry,
            UiToHost::PrepareForUpdate,
            UiToHost::QuitApp,
        ];

        let mut ui_buf = Vec::new();
        for msg in &ui_msgs {
            write_ipc_message(&mut ui_buf, msg).expect("serialize UiToHost");
        }
        let mut ui_reader = Cursor::new(ui_buf);
        for expected in &ui_msgs {
            let line = read_ipc_line_bounded(&mut ui_reader, MAX_IPC_LINE_BYTES)
                .expect("read line")
                .expect("non-empty line");
            let decoded: UiToHost = serde_json::from_str(&line).expect("deserialize UiToHost");
            assert_eq!(&decoded, expected);
        }
        assert_eq!(
            read_ipc_line_bounded(&mut ui_reader, MAX_IPC_LINE_BYTES).expect("eof"),
            None
        );
    }

    #[test]
    fn read_ipc_line_bounded_rejects_oversized_line_and_returns_none_on_eof() {
        let mut empty = Cursor::new(Vec::<u8>::new());
        assert_eq!(read_ipc_line_bounded(&mut empty, 16).expect("eof"), None);

        let exact = format!("{}\n", "a".repeat(16));
        let mut exact_reader = Cursor::new(exact.into_bytes());
        assert_eq!(
            read_ipc_line_bounded(&mut exact_reader, 16).expect("exact ok"),
            Some("a".repeat(16))
        );

        let crlf = b"hello\r\nworld\n".to_vec();
        let mut crlf_reader = Cursor::new(crlf);
        assert_eq!(
            read_ipc_line_bounded(&mut crlf_reader, 16).expect("crlf line 1"),
            Some("hello".to_string())
        );
        assert_eq!(
            read_ipc_line_bounded(&mut crlf_reader, 16).expect("crlf line 2"),
            Some("world".to_string())
        );

        let too_big = format!("{}\n", "b".repeat(17));
        let mut too_big_reader = Cursor::new(too_big.into_bytes());
        let err = read_ipc_line_bounded(&mut too_big_reader, 16).expect_err("oversized must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let huge_no_nl = vec![b'x'; MAX_IPC_LINE_BYTES + 1];
        let mut huge_reader = Cursor::new(huge_no_nl);
        let err = read_ipc_line_bounded(&mut huge_reader, MAX_IPC_LINE_BYTES)
            .expect_err("oversized without newline must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct ChannelReader {
        rx: mpsc::Receiver<Vec<u8>>,
        current: Cursor<Vec<u8>>,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            loop {
                let n = self.current.read(buf)?;
                if n > 0 {
                    return Ok(n);
                }
                match self.rx.recv() {
                    Ok(chunk) => self.current = Cursor::new(chunk),
                    Err(_) => return Ok(0),
                }
            }
        }
    }

    #[test]
    fn host_ipc_bridge_delivers_messages_and_update_ready() {
        let written = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>();
        let bridge = HostIpcBridge::from_io(
            ChannelReader {
                rx: in_rx,
                current: Cursor::new(Vec::new()),
            },
            SharedWriter(Arc::clone(&written)),
        );

        bridge
            .send(&UiToHost::ReloadSettings)
            .expect("send ReloadSettings");
        let raw_out = String::from_utf8(written.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .expect("utf8 output");
        let sent: UiToHost = serde_json::from_str(raw_out.trim()).expect("parse UiToHost");
        assert_eq!(sent, UiToHost::ReloadSettings);

        let mut line1 = Vec::new();
        write_ipc_message(&mut line1, &HostToUi::TrayAvailability { available: true })
            .expect("encode TrayAvailability");
        in_tx.send(line1).expect("push line1");

        let mut line2 = Vec::new();
        write_ipc_message(&mut line2, &HostToUi::UpdateReady).expect("encode UpdateReady");
        in_tx.send(line2).expect("push line2");

        assert!(bridge.wait_for_update_ready(Duration::from_secs(1)));

        let mut received = Vec::new();
        while let Ok(msg) = bridge.try_recv() {
            received.push(msg);
        }
        assert!(received.contains(&HostToUi::TrayAvailability { available: true }));
    }

    #[test]
    fn host_ipc_bridge_wait_for_update_ready_returns_false_on_eof() {
        let written = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>();
        drop(in_tx);
        let bridge = HostIpcBridge::from_io(
            ChannelReader {
                rx: in_rx,
                current: Cursor::new(Vec::new()),
            },
            SharedWriter(written),
        );
        assert!(!bridge.wait_for_update_ready(Duration::from_millis(500)));
    }
}

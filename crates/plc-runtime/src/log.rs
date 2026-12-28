//! Lines on stderr. One thread writes them, so nobody else waits when stderr isn't read.

use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

const QUEUE: usize = 1000;

enum Item {
    Line(String),
    /// Answered when everything before it is written.
    Flush(SyncSender<()>),
}

struct Logger {
    items: SyncSender<Item>,
    /// Lines that found the queue full and are not reported yet.
    dropped: Arc<AtomicU64>,
}

impl Logger {
    fn start(output: impl Write + Send + 'static, queue: usize) -> io::Result<Self> {
        let (items, received) = sync_channel(queue);
        let dropped = Arc::new(AtomicU64::new(0));
        let for_thread = Arc::clone(&dropped);
        thread::Builder::new()
            .name("plc-log".to_string())
            .spawn(move || write_items(output, &received, &for_thread))?;
        Ok(Self { items, dropped })
    }

    fn line(&self, text: String) {
        if self.items.try_send(Item::Line(text)).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        let (written, wait) = sync_channel(1);
        let mut item = Item::Flush(written);
        while let Err(e) = self.items.try_send(item) {
            let TrySendError::Full(back) = e else {
                return false;
            };
            if Instant::now() >= deadline {
                return false;
            }
            item = back;
            thread::sleep(Duration::from_millis(5));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        wait.recv_timeout(left).is_ok()
    }
}

/// An error in writing is ignored: there is no other place to tell it.
fn write_items(mut output: impl Write, items: &Receiver<Item>, dropped: &AtomicU64) {
    for item in items {
        match item {
            Item::Line(text) => {
                let _ = output.write_all(format!("{text}\n").as_bytes());
            }
            Item::Flush(written) => {
                let _ = written.try_send(());
            }
        }
        let count = dropped.swap(0, Ordering::Relaxed);
        if count > 0 {
            let text = format!("WARN Log: {count} lines are missing here, nobody read them\n");
            let _ = output.write_all(text.as_bytes());
        }
    }
}

/// `None` when the thread could not start. Then there are no lines.
fn logger() -> Option<&'static Logger> {
    static LOGGER: OnceLock<Option<Logger>> = OnceLock::new();
    LOGGER
        .get_or_init(|| Logger::start(io::stderr(), QUEUE).ok())
        .as_ref()
}

/// Starts the thread. Call it before the scan starts, because the thread inherits the priority of
/// the one that makes it.
pub fn start() {
    logger();
}

/// Never waits.
pub fn line(text: String) {
    if let Some(logger) = logger() {
        logger.line(text);
    }
}

/// Waits until all lines are written, but not longer than `limit`.
pub fn flush(limit: Duration) {
    if let Some(logger) = logger() {
        logger.flush(limit);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Writes to a buffer while the test doesn't hold the lock.
    #[derive(Clone, Default)]
    struct Pipe(Arc<Mutex<Vec<u8>>>);

    impl Write for Pipe {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_blocked_output_drops_lines_and_says_how_many() {
        let pipe = Pipe::default();
        let logger = Logger::start(pipe.clone(), 4).unwrap();
        let blocked = pipe.0.lock().unwrap();
        for i in 0..100 {
            logger.line(format!("line {i}")); // waiting here would never end
        }
        assert!(!logger.flush(Duration::from_millis(20)));
        drop(blocked);

        assert!(logger.flush(Duration::from_secs(30)));
        logger.line("the last".to_string());
        assert!(logger.flush(Duration::from_secs(30)));
        let text = String::from_utf8(pipe.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "line 0");
        assert_eq!(*lines.last().unwrap(), "the last");
        let written = lines.iter().filter(|l| l.starts_with("line")).count();
        let missing: usize = lines
            .iter()
            .filter_map(|l| l.strip_prefix("WARN Log: ")?.split(' ').next())
            .map(|count| count.parse::<usize>().unwrap())
            .sum();
        assert!(written <= 5, "{text}");
        assert_eq!(written + missing, 100, "{text}");
    }
}

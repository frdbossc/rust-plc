//! Moves frames between ethercrab and the network, on its own thread.
//!
//! ethercrab has such a loop too, but that ends at the first frame that comes too late, and then
//! this process can't use the bus any more. With a timeout as short as a scan, late frames are
//! normal. Here they are dropped, and after an error the network is opened again.

use std::fs::File;
use std::future::Future;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsFd;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use ethercrab::error::Error;
use ethercrab::{PduRx, PduTx};
use nix::poll::{poll, PollFd, PollFlags, PollTimeout};
use nix::sys::eventfd::{EfdFlags, EventFd};
use plc_rt::{apply_rt_settings, RtConfig};

/// The longest Ethernet frame, with room to spare.
const FRAME_BYTES: usize = 1600;
/// Between two attempts to open the network.
const REOPEN_PAUSE: Duration = Duration::from_millis(200);

/// Opens something that gives and takes whole frames without waiting: a raw socket, or in tests
/// one end of a socket pair.
pub type Open = Box<dyn FnMut() -> io::Result<File> + Send>;

#[derive(Default)]
struct Shared {
    quit: AtomicBool,
    /// The thread is busy with a frame that waits to be sent.
    is_sending: AtomicBool,
    is_open: AtomicBool,
    /// Why no frames can be moved at the moment.
    problem: Mutex<Option<String>>,
}

/// The thread ends when this is dropped.
pub struct Link {
    shared: Arc<Shared>,
    wake: Arc<WakeUp>,
}

struct WakeUp(EventFd);

impl Wake for WakeUp {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        // This only fails when it is awake already.
        let _ = self.0.write(1);
    }
}

impl Link {
    pub fn start(
        open: Open,
        tx: PduTx<'static>,
        rx: PduRx<'static>,
        rt: RtConfig,
    ) -> io::Result<Self> {
        let flags = EfdFlags::EFD_NONBLOCK | EfdFlags::EFD_CLOEXEC;
        let wake = Arc::new(WakeUp(EventFd::from_value_and_flags(0, flags)?));
        let shared = Arc::new(Shared::default());
        let mover = Mover {
            tx,
            rx,
            wake: Arc::clone(&wake),
            shared: Arc::clone(&shared),
        };
        thread::Builder::new()
            .name("plc-ethercat".to_string())
            .spawn(move || {
                let _ = apply_rt_settings(&rt);
                mover.run(open);
            })?;
        Ok(Self { shared, wake })
    }

    /// The error says why there is no network.
    pub fn wait_until_open(&self, limit: Duration) -> Result<(), String> {
        let start = Instant::now();
        while !self.shared.is_open.load(Ordering::Acquire) {
            if start.elapsed() >= limit {
                let problem = self.shared.problem.lock();
                let problem = problem.unwrap_or_else(PoisonError::into_inner).clone();
                return Err(problem.unwrap_or_else(|| "the network does not open".to_string()));
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    /// Runs `future` until `deadline`. `None` when it isn't done by then; the frame it waits for
    /// is lost then.
    pub fn block_on_until<T>(
        &self,
        waker: &Waker,
        deadline: Instant,
        future: impl Future<Output = T>,
    ) -> Option<T> {
        let mut future = pin!(future);
        let mut context = Context::from_waker(waker);
        loop {
            if let Poll::Ready(result) = future.as_mut().poll(&mut context) {
                return Some(result);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            thread::park_timeout(left);
        }
        // Dropping the future while its frame is on the way into the network would leave the
        // place of that frame occupied. That takes microseconds.
        for _ in 0..1000 {
            if !self.shared.is_sending.load(Ordering::Acquire) {
                break;
            }
            std::hint::spin_loop();
        }
        None
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        self.wake.wake_by_ref();
    }
}

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Wakes the thread that calls this.
pub fn waker_of_this_thread() -> Waker {
    Waker::from(Arc::new(Unpark(thread::current())))
}

struct Mover {
    tx: PduTx<'static>,
    rx: PduRx<'static>,
    wake: Arc<WakeUp>,
    shared: Arc<Shared>,
}

impl Mover {
    fn run(mut self, mut open: Open) {
        while !self.shared.quit.load(Ordering::Acquire) {
            let error = match open() {
                Ok(network) => {
                    self.shared.is_open.store(true, Ordering::Release);
                    let result = self.move_frames(&network);
                    self.shared.is_open.store(false, Ordering::Release);
                    match result {
                        Ok(()) => return,
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            };
            let mut problem = self.shared.problem.lock();
            **problem.as_mut().unwrap_or_else(|e| e.get_mut()) = Some(error.to_string());
            drop(problem);
            thread::sleep(REOPEN_PAUSE);
        }
    }

    /// Ends without an error when the link is dropped. Doesn't allocate.
    fn move_frames(&mut self, mut network: &File) -> io::Result<()> {
        let waker = Waker::from(Arc::clone(&self.wake));
        let mut frame = [0; FRAME_BYTES];
        loop {
            // First the waker and then the frames, so none is forgotten.
            self.tx.replace_waker(&waker);
            self.shared.is_sending.store(true, Ordering::Release);
            let sent = self.send_all(network);
            self.shared.is_sending.store(false, Ordering::Release);
            let is_full = match sent {
                Err(e) if e.kind() == ErrorKind::WouldBlock => true,
                other => other.map(|()| false)?,
            };

            let timeout = if is_full {
                PollTimeout::from(1u8)
            } else {
                PollTimeout::NONE
            };
            let mut ready = [
                PollFd::new(network.as_fd(), PollFlags::POLLIN),
                PollFd::new(self.wake.0.as_fd(), PollFlags::POLLIN),
            ];
            match poll(&mut ready, timeout) {
                Ok(_) | Err(nix::Error::EINTR) => {}
                Err(e) => return Err(e.into()),
            }
            if self.shared.quit.load(Ordering::Acquire) {
                return Ok(());
            }
            let _ = self.wake.0.read(); // empty when a frame ended the wait
            loop {
                match network.read(&mut frame) {
                    // One that is too late, or not ours, is an error here and nothing else.
                    Ok(len) => drop(self.rx.receive_frame(&frame[..len])),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }

    fn send_all(&mut self, mut network: &File) -> io::Result<()> {
        while let Some(frame) = self.tx.next_sendable_frame() {
            let mut result = Ok(());
            let _ = frame.send_blocking(|bytes| {
                network.write(bytes).map_err(|e| {
                    result = Err(e);
                    Error::SendFrame
                })
            });
            result?;
        }
        Ok(())
    }
}

/// A raw socket for EtherCAT frames on a network interface.
pub fn open_interface(name: &str) -> io::Result<File> {
    use nix::ifaddrs::getifaddrs;
    use nix::sys::socket::bind;
    use rustix::net::{socket_with, AddressFamily, Protocol, SocketFlags, SocketType};
    use std::num::NonZeroU32;
    use std::os::fd::AsRawFd;

    const ETHERCAT: u16 = 0x88A4;

    let address = getifaddrs()?
        .filter(|interface| interface.interface_name == name)
        .find_map(|interface| interface.address?.as_link_addr().copied())
        .ok_or_else(|| {
            let text = format!("there is no network interface {name:?}");
            io::Error::new(ErrorKind::NotFound, text)
        })?;
    let protocol = NonZeroU32::new(ETHERCAT.to_be().into()).map(Protocol::from_raw);
    let socket = socket_with(
        AddressFamily::PACKET,
        SocketType::RAW,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        protocol,
    )?;
    // The address has no protocol, so the one of the socket stays.
    bind(socket.as_raw_fd(), &address)?;
    Ok(File::from(socket))
}

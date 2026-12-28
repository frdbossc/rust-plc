//! The scan engine for Linux: timing, watchdogs, trace, jitter, and lock-free buffers between
//! the scan and the other threads.

pub mod clock;
pub mod engine;
pub mod error_limit;
pub mod hw_watchdog;
pub mod jitter;
pub mod linux;
pub mod pulse;
pub mod spsc;
mod sync;
pub mod trace;
pub mod triple_buffer;

pub use clock::{monotonic_now_ns, sleep_until_ns};
pub use engine::{CyclicEngine, EngineConfig, EngineReport, OverrunPolicy, ScanChannels};
pub use error_limit::ErrorLimit;
pub use hw_watchdog::HardwareWatchdog;
pub use jitter::{JitterSnapshot, JitterStats, HISTOGRAM_BUCKETS};
pub use linux::{apply_rt_settings, prefault_stack, RtApplyReport, RtConfig};
pub use pulse::{Pulse, PulseWatch};
pub use spsc::{channel as spsc_channel, Consumer as SpscConsumer, Producer as SpscProducer};
pub use trace::{TraceCapture, TraceRecorder, TraceSample, POST_TRIGGER_SAMPLES, TRACE_CAPACITY};
pub use triple_buffer::{
    triple_buffer, triple_buffer_of, Reader as TripleBufferReader, Writer as TripleBufferWriter,
};

//! Linux `PREEMPT_RT` execution engine, deterministic timing, hardware
//! `/dev/watchdog`, 1 kHz black-box oscilloscope trace recorder, jitter tracking,
//! and wait-free inter-thread communication (SPSC ring buffer & triple buffer).

pub mod clock;
pub mod engine;
pub mod hw_watchdog;
pub mod jitter;
pub mod linux;
pub mod spsc;
pub mod trace;
pub mod triple_buffer;

pub use clock::{monotonic_now_ns, sleep_until_ns};
pub use engine::{CommissioningChannels, CyclicEngine, EngineConfig, EngineReport, OverrunPolicy};
pub use hw_watchdog::HardwareWatchdog;
pub use jitter::{JitterSnapshot, JitterStats, HISTOGRAM_BUCKETS};
pub use linux::{apply_rt_settings, prefault_stack, RtApplyReport, RtConfig};
pub use spsc::{channel as spsc_channel, Consumer as SpscConsumer, Producer as SpscProducer};
pub use trace::{TraceCapture, TraceRecorder, TraceSample, POST_TRIGGER_SAMPLES, TRACE_CAPACITY};
pub use triple_buffer::{
    triple_buffer, Reader as TripleBufferReader, Writer as TripleBufferWriter,
};

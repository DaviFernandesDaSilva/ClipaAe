//! Live performance counters for the Settings "Desempenho" tab.
//!
//! One `PerfShared` lives for the whole recorder process: the supervisor
//! resets the drop counter when the clipper toggles or the capture target
//! changes, capture sessions publish their buffer/encoder here, and the
//! IPC status handler reads a snapshot. Watchdog restarts replace the
//! session but keep the drop counter, so a freeze that caused drops does
//! not erase its own evidence.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use encore_common::ipc::PerfStats;
use encore_encode::{BitrateWindow, RingBuffer};

struct PerfSession {
    buffer: Arc<Mutex<RingBuffer>>,
    encoder_name: String,
    out_width: u32,
    out_height: u32,
}

pub struct PerfShared {
    dropped: AtomicU64,
    window: Mutex<BitrateWindow>,
    session: Mutex<Option<PerfSession>>,
}

impl PerfShared {
    pub fn new() -> Self {
        Self {
            dropped: AtomicU64::new(0),
            window: Mutex::new(BitrateWindow::new()),
            session: Mutex::new(None),
        }
    }

    pub fn reset_drops(&self) {
        self.dropped.store(0, Ordering::Relaxed);
    }

    pub fn add_dropped(&self, n: u64) {
        self.dropped.fetch_add(n, Ordering::Relaxed);
    }

    pub fn record_bytes(&self, bytes: u64) {
        self.window.lock().unwrap().record(bytes, Instant::now());
    }

    pub fn set_session(
        &self,
        buffer: Arc<Mutex<RingBuffer>>,
        encoder_name: String,
        out_width: u32,
        out_height: u32,
    ) {
        *self.window.lock().unwrap() = BitrateWindow::new();
        *self.session.lock().unwrap() = Some(PerfSession {
            buffer,
            encoder_name,
            out_width,
            out_height,
        });
    }

    pub fn clear_session(&self) {
        *self.session.lock().unwrap() = None;
    }

    pub fn snapshot(&self) -> Option<PerfStats> {
        let session = self.session.lock().unwrap();
        let session = session.as_ref()?;
        let buffer = session.buffer.lock().unwrap();
        Some(PerfStats {
            buffer_bytes: buffer.live_bytes() as u64,
            buffer_max_bytes: buffer.max_bytes() as u64,
            buffer_secs_held: buffer.available_duration().as_secs_f32(),
            encoder_name: session.encoder_name.clone(),
            measured_bitrate_bps: self.window.lock().unwrap().bps(Instant::now()),
            dropped_frames: self.dropped.load(Ordering::Relaxed),
            process_memory_bytes: process_memory_bytes(),
            out_width: session.out_width,
            out_height: session.out_height,
        })
    }
}

impl Default for PerfShared {
    fn default() -> Self {
        Self::new()
    }
}

/// Working set of this process, for the "app vs buffer" split in the UI.
fn process_memory_bytes() -> Option<u64> {
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb).as_bool()
    };
    ok.then_some(counters.WorkingSetSize as u64)
}

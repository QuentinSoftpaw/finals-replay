//! One clock for everything. Capture frames and WASAPI packets are stamped in
//! QPC 100ns units; this converts them to unix-epoch milliseconds consistently.

use std::sync::OnceLock;

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

struct Base {
    freq: i64,
    /// epoch_100ns - qpc_100ns at calibration time
    offset_100ns: i64,
}

static BASE: OnceLock<Base> = OnceLock::new();

fn base() -> &'static Base {
    BASE.get_or_init(|| {
        let mut f = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        let q = raw_qpc_100ns(f);
        let epoch_100ns = chrono::Utc::now().timestamp_micros() * 10;
        Base { freq: f, offset_100ns: epoch_100ns - q }
    })
}

fn raw_qpc_100ns(freq: i64) -> i64 {
    let mut c = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
    }
    ((c as i128) * 10_000_000 / (freq.max(1) as i128)) as i64
}

/// Current QPC time in 100ns units (same base as WGC SystemRelativeTime).
pub fn qpc_100ns() -> i64 {
    raw_qpc_100ns(base().freq)
}

/// Convert a QPC 100ns timestamp to unix epoch milliseconds.
pub fn qpc_to_epoch_ms(t100ns: i64) -> i64 {
    (t100ns + base().offset_100ns) / 10_000
}

pub fn now_ms() -> i64 {
    qpc_to_epoch_ms(qpc_100ns())
}

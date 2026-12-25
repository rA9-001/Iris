//! Millisecond timings for the launch path, written only when `IRIS_TRACE=1`, to
//! `%TEMP%\iris-trace-<pid>.log`. Startup regressions are invisible without numbers.

use std::{fmt::Arguments, io::Write, sync::OnceLock};
use windows::Win32::{
    Foundation::FILETIME,
    System::{
        SystemInformation::GetSystemTimePreciseAsFileTime,
        Threading::{GetCurrentProcess, GetProcessTimes},
    },
};

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IRIS_TRACE").is_some_and(|v| v == "1"))
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

/// Milliseconds since Windows created the process, so the loader's share is counted too.
fn since_process_start() -> f64 {
    static START: OnceLock<u64> = OnceLock::new();
    let start = *START.get_or_init(|| {
        let (mut created, mut a, mut b, mut c) = Default::default();
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut a, &mut b, &mut c) }
            .map_or(0, |_| ticks(created))
    });
    let now = ticks(unsafe { GetSystemTimePreciseAsFileTime() });
    now.saturating_sub(start) as f64 / 10_000.0
}

pub fn write(stage: Arguments) {
    let line = format!("{:8.0}ms  {stage}\n", since_process_start());
    let path = std::env::temp_dir().join(format!("iris-trace-{}.log", std::process::id()));
    // Tracing must never be able to break a launch, so a failed write is dropped.
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Records a stage. Costs one atomic load when tracing is off.
#[macro_export]
macro_rules! mark {
    ($($arg:tt)*) => {
        if $crate::trace::enabled() { $crate::trace::write(format_args!($($arg)*)) }
    };
}

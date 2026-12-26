//! Process-local counters. Called only while Diagnostics is open. No task enumeration,
//! system performance counters, background sampler or process handles to close.
use std::time::{Duration, Instant};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

pub const INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
pub struct Reading {
    pub cpu: Option<f64>,
    pub ram_mib: usize,
    pub peak_mib: usize,
    pub private_mib: usize,
}

#[derive(Default)]
pub struct Meter {
    previous: Option<(Instant, u64)>,
    reading: Option<Reading>,
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn percent(delta: u64, duration: Duration, cores: usize) -> f64 {
    let capacity = duration.as_secs_f64() * cores.max(1) as f64;
    // Each unit is a hundred nanoseconds of time spent on one logical core.
    (delta as f64 / 100_000.0 / capacity).clamp(0.0, 100.0)
}

impl Meter {
    pub fn sample(&mut self) -> Option<Reading> {
        if self.previous.is_some_and(|(at, _)| at.elapsed() < INTERVAL) {
            return self.reading;
        }
        let now = Instant::now();
        let mut memory = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let (mut born, mut exited) = (FILETIME::default(), FILETIME::default());
        let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
        // SAFETY: the pseudo-handle is always this process. The documented extended
        // structure has the base prefix with cb set to the size of the full buffer.
        // All four time pointers point to distinct, live FILETIME values.
        unsafe {
            let process = GetCurrentProcess();
            if !K32GetProcessMemoryInfo(process, (&raw mut memory).cast(), memory.cb).as_bool() {
                return None;
            }
            GetProcessTimes(process, &mut born, &mut exited, &mut kernel, &mut user).ok()?;
        }
        let total = ticks(kernel) + ticks(user);
        let cpu = self.previous.map(|(at, previous)| {
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            percent(
                total.saturating_sub(previous),
                now.duration_since(at),
                cores,
            )
        });
        self.previous = Some((now, total));
        let mib = |bytes: usize| (bytes + 524_288) / 1_048_576;
        self.reading = Some(Reading {
            cpu,
            ram_mib: mib(memory.WorkingSetSize),
            peak_mib: mib(memory.PeakWorkingSetSize),
            private_mib: mib(memory.PrivateUsage),
        });
        self.reading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cpu_normalizes_across_cores_and_a_second_frame_reuses_the_same_sample() {
        assert_eq!(percent(10_000_000, INTERVAL, 8), 12.5);
        assert_eq!(percent(10_000_000, INTERVAL * 2, 8), 6.25);
        assert_eq!(percent(0, INTERVAL, 32), 0.0);
        let mut meter = Meter::default();
        let first = meter.sample().expect("Windows process counters");
        assert!(first.peak_mib >= first.ram_mib && first.ram_mib > 0);
        assert!(first.cpu.is_none());
        let saved = meter.previous;
        assert!(meter.sample().unwrap().cpu.is_none());
        assert_eq!(saved, meter.previous);
    }
}

//! What a piece of store work costs, for the ignored benchmarks: the SQL it runs and the CPU time
//! of its thread. Nothing here is part of the app.

use super::Store;
use rusqlite::ffi;
use std::ffi::{c_int, c_uint, c_void};

/// The SQL one connection ran.
#[derive(Default)]
pub(crate) struct Sql {
    pub(crate) statements: u64,
    /// Bytes of text in the rows read.
    pub(crate) read: u64,
}

unsafe extern "C" fn count(
    event: c_uint,
    sql: *mut c_void,
    statement: *mut c_void,
    _: *mut c_void,
) -> c_int {
    // SAFETY: `Store::sql_of` keeps `sql` alive while the trace is on, and SQLite passes the
    // statement it is running.
    unsafe {
        let sql = &mut *sql.cast::<Sql>();
        let statement = statement.cast::<ffi::sqlite3_stmt>();
        if event == ffi::SQLITE_TRACE_STMT as c_uint {
            sql.statements += 1;
        } else {
            for column in 0..ffi::sqlite3_column_count(statement) {
                if ffi::sqlite3_column_type(statement, column) == ffi::SQLITE_TEXT {
                    sql.read += ffi::sqlite3_column_bytes(statement, column) as u64;
                }
            }
        }
    }
    0
}

impl Store {
    /// Counts what this connection runs until [`Self::stop_counting`] gives the counts back.
    pub(crate) fn count_sql(&self) -> *mut Sql {
        let sql = Box::into_raw(Box::<Sql>::default());
        // SAFETY: the connection is open, and `sql` lives until `stop_counting`.
        unsafe {
            ffi::sqlite3_trace_v2(
                self.connection.handle(),
                (ffi::SQLITE_TRACE_STMT | ffi::SQLITE_TRACE_ROW) as c_uint,
                Some(count),
                sql.cast(),
            );
        }
        sql
    }

    pub(crate) fn stop_counting(&self, sql: *mut Sql) -> Sql {
        // SAFETY: `sql` came from `count_sql`, and the trace that used it is switched off first.
        unsafe {
            ffi::sqlite3_trace_v2(self.connection.handle(), 0, None, std::ptr::null_mut());
            *Box::from_raw(sql)
        }
    }
}

/// CPU cycles this thread has used; other work on the machine does not add to them.
#[cfg(windows)]
fn cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> c_int;
    }
    let mut cycles = 0;
    // SAFETY: the pseudo handle of this thread and a place to write to.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

#[cfg(not(windows))]
fn cycles() -> u64 {
    use std::sync::LazyLock;
    use std::time::Instant;
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_nanos() as u64
}

/// Times pieces of work in milliseconds of CPU.
pub(crate) struct Cpu {
    per_ms: f64,
}

impl Cpu {
    /// Learns how many cycles a millisecond has: the most a busy thread gets in one, over several
    /// tries, since one that is interrupted gets fewer.
    pub(crate) fn new() -> Self {
        let per_ms = (0..20)
            .map(|_| {
                let (from, start) = (cycles(), std::time::Instant::now());
                while start.elapsed().as_micros() < 5_000 {
                    std::hint::spin_loop();
                }
                (cycles() - from) as f64 / (start.elapsed().as_secs_f64() * 1e3)
            })
            .fold(0.0, f64::max);
        Self { per_ms }
    }

    pub(crate) fn ms<R>(&self, work: impl FnOnce() -> R) -> (R, f64) {
        let from = cycles();
        let result = std::hint::black_box(work());
        (result, (cycles() - from) as f64 / self.per_ms)
    }
}

/// The median, least and most of `times`.
pub(crate) fn spread(mut times: Vec<f64>) -> String {
    times.sort_by(f64::total_cmp);
    format!(
        "{:8.3} ms [{:.3}..{:.3}] n={}",
        times[times.len() / 2],
        times[0],
        times[times.len() - 1],
        times.len()
    )
}

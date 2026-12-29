//! What one changed layout or tab costs to save, by how many others there are. Run in release
//! mode on each revision (synthetic data, a database file of its own, no network):
//! `cargo test --release --lib save_benchmark -- --ignored --nocapture --test-threads=1`.
//! `SAVE_BENCH_LAYOUTS`, `SAVE_BENCH_TABS` and `SAVE_BENCH_DRAWINGS` take comma-separated sizes,
//! `SAVE_BENCH_SYNC=1` turns sync on and `SAVE_BENCH_MS` sets how long each of three batches runs.
use super::*;
use rusqlite::ffi;
use std::ffi::{c_int, c_uint, c_void};

#[derive(Default)]
struct Work {
    statements: u64,
    read_bytes: u64,
    written_pages: i64,
}

/// Counts finished statements (those of triggers are part of theirs) and the text handed out.
unsafe extern "C" fn seen(
    event: c_uint,
    work: *mut c_void,
    of: *mut c_void,
    _: *mut c_void,
) -> c_int {
    // SAFETY: SQLite calls this only between the two `sqlite3_trace_v2` calls of `work_of`, with
    // the `Work` given there and the statement that ran.
    unsafe {
        let work = &mut *work.cast::<Work>();
        let statement = of.cast::<ffi::sqlite3_stmt>();
        if event == ffi::SQLITE_TRACE_ROW as c_uint {
            for column in 0..ffi::sqlite3_column_count(statement) {
                if ffi::sqlite3_column_type(statement, column) == ffi::SQLITE_TEXT {
                    work.read_bytes += ffi::sqlite3_column_bytes(statement, column) as u64;
                }
            }
        } else {
            work.statements += 1;
        }
    }
    0
}

fn work_of(store: &SharedStore, f: impl FnOnce()) -> Work {
    // SAFETY: the connection lives in `store` for the whole call.
    let connection = unsafe { store.lock().unwrap().raw_connection().handle() };
    let written = |now: &mut i32| {
        let mut most = 0;
        // SAFETY: as above; both out-pointers are valid.
        unsafe {
            ffi::sqlite3_db_status(
                connection,
                ffi::SQLITE_DBSTATUS_CACHE_WRITE,
                now,
                &mut most,
                1,
            )
        };
    };
    let mut pages = 0;
    written(&mut pages);
    let work = Box::into_raw(Box::<Work>::default());
    // SAFETY: `work` outlives the trace, which is taken off before it is freed.
    unsafe {
        ffi::sqlite3_trace_v2(
            connection,
            (ffi::SQLITE_TRACE_PROFILE | ffi::SQLITE_TRACE_ROW) as c_uint,
            Some(seen),
            work.cast(),
        );
    }
    f();
    // SAFETY: as above.
    let mut work = unsafe {
        ffi::sqlite3_trace_v2(connection, 0, None, std::ptr::null_mut());
        *Box::from_raw(work)
    };
    written(&mut pages);
    work.written_pages = i64::from(pages);
    work
}

#[cfg(windows)]
fn cpu_ms() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the current thread's pseudo handle and four valid out-pointers.
    unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut made,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    };
    let ms = |time: FILETIME| {
        ((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) as f64 / 1e4
    };
    ms(kernel) + ms(user)
}

#[cfg(not(windows))]
fn cpu_ms() -> f64 {
    f64::NAN
}

/// Prints the work of one run and the median, lowest and highest of three timed batches.
/// `before` runs ahead of each run and is not timed.
fn measure(label: &str, store: &SharedStore, mut before: impl FnMut(), mut f: impl FnMut()) {
    let budget: u128 = std::env::var("SAVE_BENCH_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(250);
    before();
    f();
    before();
    let work = work_of(store, &mut f);
    let mut batches: Vec<(f64, f64)> = (0..3)
        .map(|_| {
            let (mut wall, mut cpu, mut runs) = (Duration::ZERO, 0.0, 0u32);
            while runs == 0 || wall.as_millis() < budget {
                before();
                let (start, cpu_start) = (Instant::now(), cpu_ms());

                f();
                wall += start.elapsed();
                cpu += cpu_ms() - cpu_start;
                runs += 1;
            }
            (
                cpu / f64::from(runs),
                wall.as_secs_f64() * 1e3 / f64::from(runs),
            )
        })
        .collect();
    batches.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!(
        "{label} | statements {} | read {} KB | written {} KB | CPU ms {:.3} [{:.3}..{:.3}] | wall ms {:.3}",
        work.statements,
        work.read_bytes / 1024,
        work.written_pages * 4,
        batches[1].0,
        batches[0].0,
        batches[2].0,
        batches[1].1,
    );
}

fn sizes(name: &str, default: &[u64]) -> Vec<u64> {
    std::env::var(name).map_or(default.to_vec(), |value| {
        value
            .split(',')
            .filter_map(|size| size.parse().ok())
            .collect()
    })
}

fn database(tag: &str) -> (std::path::PathBuf, SharedStore) {
    let path = crate::store::other_writer::database(&format!("save-{tag}"));
    let store = Store::open(&path).unwrap();
    if std::env::var_os("SAVE_BENCH_SYNC").is_some() {
        let mut state = store.ensure_sync_state("PC", "hw").unwrap();
        state.enabled = true;
        state.initial_sync_done = true;
        store.save_sync_state(&state).unwrap();
    }
    (path, Arc::new(Mutex::new(store)))
}

fn first(tabs: &TabState, f: impl FnOnce(&mut ChartWorkspace)) {
    let mut f = Some(f);
    tabs.each_chart(|workspace| {
        if let Some(f) = f.take() {
            f(workspace);
        }
    });
}

fn tabs(store: &SharedStore, count: u64, drawings: u64) -> TabState {
    let tabs = open(
        store,
        PersistedSession {
            tabs: (1..=count)
                .map(|id| chart(id, DataSource::Ibkr, "NVDA"))
                .collect(),
            desktop: Desktop::default(),
            next_id: count + 1,
        },
    );
    tabs.each_chart(|workspace| workspace.draw_rectangles(drawings));
    tabs
}

#[test]
#[ignore = "manual save benchmark"]
fn save_one_layout() {
    for drawings in sizes("SAVE_BENCH_DRAWINGS", &[1, 20]) {
        for layouts in sizes("SAVE_BENCH_LAYOUTS", &[1, 10, 50, 200]) {
            let (path, db) = database("layouts");
            let tabs = tabs(&db, 1, drawings);
            first(&tabs, |workspace| {
                let views: Vec<_> = (1..=layouts).map(|id| workspace.as_layout(id)).collect();
                db.lock().unwrap().replace_saved_views(&views).unwrap();
                workspace.adopt_layout(layouts.div_ceil(2));
            });
            let label = format!("{layouts} layouts x {drawings} drawings");
            let ctx = egui::Context::default();
            let mut left = 0;
            let mut save = || {
                left += 1;
                first(&tabs, |workspace| {
                    workspace.move_first_rectangle(left);
                    workspace.save_layout(&ctx);
                });
            };
            measure(
                &format!("{label}: one drawing moved"),
                &db,
                || {},
                &mut save,
            );
            let mut on = false;
            measure(
                &format!("{label}: autosave switched"),
                &db,
                || {},
                || {
                    on = !on;
                    first(&tabs, |workspace| workspace.switch_autosave(on));
                },
            );
            measure(
                &format!("{label}: first save after a start"),
                &db,
                || *db.lock().unwrap() = Store::open(&path).unwrap(),
                &mut save,
            );
        }
    }
}

#[test]
#[ignore = "manual save benchmark"]
fn save_one_tab() {
    for drawings in sizes("SAVE_BENCH_DRAWINGS", &[1, 20]) {
        for count in sizes("SAVE_BENCH_TABS", &[1, 10, 40]) {
            let (_path, db) = database("tabs");
            let tabs = tabs(&db, count, drawings);
            let mut state = SessionState::new(vec![]);
            assert!(state.save(&db, persisted_session(&tabs)));
            let label = format!("{count} tabs x {drawings} drawings");
            measure(
                &format!("{label}: nothing changed"),
                &db,
                || {},
                || assert!(state.save(&db, persisted_session(&tabs))),
            );
            let mut left = 0;
            measure(
                &format!("{label}: one drawing moved"),
                &db,
                || {},
                || {
                    left += 1;
                    first(&tabs, |workspace| workspace.move_first_rectangle(left));
                    assert!(state.save(&db, persisted_session(&tabs)));
                },
            );
        }
    }
}

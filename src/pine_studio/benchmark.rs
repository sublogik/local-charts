//! What following the Scripts folder costs while a Pine Studio is on show: the scan of every 1.5
//! seconds alone, and the Studio's frame that makes it. Reads are the process's own count, so run it
//! alone: `cargo test --release -p local-charts --lib pine_studio::benchmark -- --ignored --nocapture
//! --test-threads=1`. `SCRIPTS=10,200` picks other sizes.
use super::*;
use crate::pine_studio::library::demo::BUNDLED;
use crate::store::Store;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessIoCounters, GetThreadTimes, IO_COUNTERS,
};

/// How long each case is repeated: thread times move in steps of 15.6 ms.
const EACH: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy)]
struct Usage {
    cpu_ms: f64,
    reads: u64,
    read_bytes: u64,
    others: u64,
}

fn usage() -> Usage {
    let mut times = [FILETIME::default(); 4];
    let mut io = IO_COUNTERS::default();
    let [born, exited, kernel, user] = &mut times;
    // SAFETY: the pseudo-handles are always valid, and each pointer is to a live value of its own.
    unsafe {
        GetThreadTimes(GetCurrentThread(), born, exited, kernel, user).unwrap();
        GetProcessIoCounters(GetCurrentProcess(), &raw mut io).unwrap();
    }
    let ms = |time: &FILETIME| {
        ((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) as f64 / 10_000.0
    };
    Usage {
        cpu_ms: ms(&times[2]) + ms(&times[3]),
        reads: io.ReadOperationCount,
        read_bytes: io.ReadTransferCount,
        others: io.OtherOperationCount,
    }
}

/// Repeats `work` and prints what one run of it took.
fn measure(scripts: usize, what: &str, least: usize, mut work: impl FnMut()) {
    let (started, before) = (Instant::now(), usage());
    let mut walls = Vec::new();
    while walls.len() < least || started.elapsed() < EACH {
        let at = Instant::now();
        work();
        walls.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    let after = usage();
    let runs = walls.len() as f64;
    walls.sort_by(f64::total_cmp);
    println!(
        "{scripts:>5} scripts | {what:<14} | cpu {:>8.3} ms | wall median {:>8.3} p95 {:>8.3} max {:>8.3} ms | {:>7.1} reads {:>9.0} bytes {:>7.1} other calls | {} runs",
        (after.cpu_ms - before.cpu_ms) / runs,
        walls[walls.len() / 2],
        walls[walls.len() * 95 / 100],
        walls[walls.len() - 1],
        (after.reads - before.reads) as f64 / runs,
        (after.read_bytes - before.read_bytes) as f64 / runs,
        (after.others - before.others) as f64 / runs,
        walls.len(),
    );
}

#[test]
#[ignore = "a measurement, not a check"]
fn following_the_scripts_folder() {
    let sizes = std::env::var("SCRIPTS").unwrap_or_else(|_| "1,10,50,200,1000".to_owned());
    for count in sizes.split(',').map(|size| size.parse().unwrap()) {
        let root = std::env::temp_dir().join(format!("studio-scan-{count}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let open = || ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
        let mut store = open();
        for index in 0..count {
            let text = format!("{}// {index}\n", BUNDLED[index % BUNDLED.len()].source);
            let made = store
                .create(
                    &format!("Script {index}"),
                    ScriptType::Indicator,
                    None,
                    true,
                )
                .unwrap();
            store.save(&made.id, &text).unwrap();
        }
        measure(count, "first scan", 3, || {
            assert_eq!(open().all_scripts().unwrap().len(), count);
        });

        let shared: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let mut studio = PineStudio::with_script_store(1, shared, Some(store));
        studio.first_load();
        let id = studio.scripts[0].id.clone();
        studio.open_script(&id);
        // As the Studio looks while it is left alone.
        for _ in 0..4 {
            studio.refresh();
            std::thread::sleep(Duration::from_millis(1500));
        }
        measure(count, "scan", 60, || {
            studio.with_store(|store| store.all_scripts()).unwrap();
        });
        let ctx = egui::Context::default();
        let mut frame = |scan: bool| {
            if scan {
                studio.last_scan = Instant::now() - Duration::from_secs(2);
            } else {
                studio.last_scan = Instant::now();
            }
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                studio.ui(ui, None);
            });
            output.textures_delta.clear();
        };
        (0..5).for_each(|_| frame(false));
        measure(count, "scan frame", 60, || frame(true));
        measure(count, "plain frame", 60, || frame(false));
        let _ = std::fs::remove_dir_all(root);
    }
}

/// The first reading of the library in a process of its own, as at launch, when its scripts were
/// imported and never saved: with what their first compile said, and without it.
#[test]
#[ignore = "a measurement, not a check"]
fn launching_after_an_import() {
    const FOLDER: &str = "LAUNCH_FOLDER";
    let store = |root: &std::path::Path| {
        ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"))
    };
    if let Some(root) = std::env::var_os(FOLDER) {
        let (at, before) = (Instant::now(), usage());
        store(root.as_ref()).all_scripts().unwrap();
        let wall = at.elapsed().as_secs_f64() * 1000.0;
        println!("LAUNCH {wall} {}", usage().cpu_ms - before.cpu_ms);
        return;
    }
    for count in [10, 50, 200] {
        let root =
            std::env::temp_dir().join(format!("studio-launch-{count}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut library = store(&root);
        for index in 0..count {
            let text = format!("{}// {index}\n", BUNDLED[index % BUNDLED.len()].source);
            library
                .create(
                    &format!("Script {index}"),
                    ScriptType::Indicator,
                    Some(&text),
                    true,
                )
                .unwrap();
        }
        for kept in [true, false] {
            if !kept {
                for script in library.all_scripts().unwrap() {
                    let path = root.join(format!("ScriptMetadata/{}/script.json", script.id));
                    let mut record: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    record["compileRecord"] = serde_json::Value::Null;
                    std::fs::write(&path, record.to_string()).unwrap();
                }
            }
            let mut walls = Vec::new();
            let mut cpu = 0.0;
            for _ in 0..25 {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "pine_studio::benchmark::launching_after_an_import",
                        "--exact",
                    ])
                    .args(["--ignored", "--nocapture"])
                    .env(FOLDER, &root)
                    .output()
                    .unwrap();
                let text = String::from_utf8_lossy(&output.stdout);
                let (_, figures) = text.split_once("LAUNCH ").expect("the child's figures");
                let mut figures = figures
                    .split_whitespace()
                    .map(|n| n.parse::<f64>().unwrap());
                walls.push(figures.next().unwrap());
                cpu += figures.next().unwrap() / 25.0;
            }
            walls.sort_by(f64::total_cmp);
            println!(
                "{count:>5} imported | compile kept {kept:<5} | cpu {cpu:>7.2} ms | wall median {:>7.2} [{:.2}..{:.2}] ms",
                walls[12], walls[0], walls[24],
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }
}

/// One save in a library of 50, and 50 scripts imported from a folder.
#[test]
#[ignore = "a measurement, not a check"]
fn saving_and_importing() {
    let root = std::env::temp_dir().join(format!("studio-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let from = root.join("from");
    std::fs::create_dir_all(&from).unwrap();
    for index in 0..50 {
        let text = format!("{}// {index}\n", BUNDLED[index % BUNDLED.len()].source);
        std::fs::write(from.join(format!("Script {index}.pine")), text).unwrap();
    }
    let mut round = 0;
    let mut import = || {
        round += 1;
        let to = root.join(round.to_string());
        let mut store = ScriptStore::new(to.join("Scripts"), to.join("ScriptMetadata"));
        assert_eq!(store.import_folder(&from).unwrap(), 50);
        store
    };
    measure(50, "import 50", 9, || drop(import()));
    let mut store = import();
    let id = store.all_scripts().unwrap()[0].id.clone();
    let mut text = 0;
    measure(50, "one save", 99, || {
        text += 1;
        let source = format!("//@version=6\nindicator(\"S\")\nplot({text})\n");
        store.save(&id, &source).unwrap();
    });
    let _ = std::fs::remove_dir_all(root);
}

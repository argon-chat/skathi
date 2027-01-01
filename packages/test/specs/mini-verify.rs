use std::env;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAC: bool = cfg!(target_os = "macos");
const PLAN: &str = include_str!("cases.txt");

#[cfg(target_os = "linux")]
fn system(pid: u32) {
    let field = |path, key: &str| {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap()
            .to_owned()
    };
    println!(
        "{} {}",
        field("/etc/os-release", "PRETTY_NAME="),
        field("/proc/cpuinfo", "model name")
    );
    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).unwrap();
    let libs: std::collections::BTreeSet<_> = maps
        .lines()
        .filter_map(|row| row.split_whitespace().nth(5))
        .filter(|p| p.contains(".so"))
        .collect();
    assert!(libs.iter().any(|name| name.contains("libicuuc.so.")));
    println!("Loaded libraries {libs:?}");
}

#[cfg(windows)]
fn system(pid: u32) {
    assert!(Command::new("powershell.exe").args(["-NoProfile", "-Command", &format!(
        "[Environment]::OSVersion.VersionString; (Get-CimInstance Win32_Processor).Name; (Get-Process -Id {pid}).Modules.FileName"
    )]).status().unwrap().success());
}

#[cfg(target_os = "macos")]
fn system(_pid: u32) {
    for (tool, args) in [
        ("sw_vers", &[][..]),
        ("sysctl", &["-n", "machdep.cpu.brand_string"][..]),
    ] {
        assert!(Command::new(tool).args(args).status().unwrap().success());
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir(dst).unwrap();
    for file in fs::read_dir(src).unwrap() {
        let file = file.unwrap();
        let to = dst.join(file.file_name());
        if file.file_type().unwrap().is_dir() {
            copy_tree(&file.path(), &to);
        } else {
            fs::copy(file.path(), to).unwrap();
        }
    }
}

fn program(dir: &Path, title: &str) -> PathBuf {
    if MAC {
        dir.join(format!("{title}.app/Contents/MacOS/{title}"))
    } else {
        dir.join(format!("{title}{}", env::consts::EXE_SUFFIX))
    }
}

fn run(exe: &Path, args: &[&str], log: &Path, expected: i32, marker: &str) {
    let mut cmd = Command::new(exe);
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("SK_") {
            cmd.env_remove(name);
        }
    }
    let stock = args.is_empty();
    if stock {
        cmd.env("SK_DATA_DIR", log.with_extension("data"));
        if MAC {
            cmd.env("DYLD_PRINT_LIBRARIES", "1");
        }
    }
    if cfg!(windows) {
        let windows = PathBuf::from(env::var_os("SystemRoot").unwrap());
        cmd.env("PATH", windows.join("System32"));
    } else {
        cmd.env("PATH", "/usr/bin:/bin");
    }
    let mut child = cmd
        .args(args)
        .env("SK_AUDIO_SILENT", "1")
        .env("SK_WINDOW_FOCUS", "never")
        .env("SK_PERF", "1")
        .stderr(File::create(log).unwrap())
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let text = fs::read_to_string(log).unwrap();
            assert!(
                !stock && status.code() == Some(expected) && text.contains(marker),
                "{exe:?} {args:?} {status}, expected {expected} {marker}\n{text}"
            );
            break;
        }
        let timeout = start.elapsed() > Duration::from_secs(45);
        if timeout
            || (stock
                && fs::read_to_string(log)
                    .unwrap()
                    .contains("boot->first-frame"))
        {
            if stock && !timeout {
                std::thread::sleep(Duration::from_secs(2));
                assert!(child.try_wait().unwrap().is_none());
                system(child.id());
            }
            child.kill().unwrap();
            child.wait().unwrap();
            let text = fs::read_to_string(log).unwrap();
            assert!(
                !timeout
                    && !text.contains("uncaught")
                    && !text.contains("unhandled rejection")
                    && !text.contains("[js:error]"),
                "{exe:?}\n{text}"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn main() {
    let root = env::current_exe().unwrap().parent().unwrap().to_owned();
    let key = format!(
        "mini-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let work = env::temp_dir().join(&key);
    fs::create_dir(&work).unwrap();
    env::set_current_dir(&work).unwrap();
    println!(
        "{}; logs in {}",
        PLAN.lines().next().unwrap(),
        work.display()
    );
    let layouts: &[&str] = if MAC {
        &["bundle"]
    } else {
        &["default", "single"]
    };
    for &layout in layouts {
        let app = |name: &str, version: i32| root.join(format!("{layout}-{name}-{version}"));
        let log = |label: &str| work.join(format!("{layout}-{label}.log"));
        let stock = program(&app("sequencer", 1), "Sequencer");
        run(&stock, &[], &log("sequencer"), 0, "");
        println!("PASS {layout} sequencer first frame");
        for name in ["invoice", "swatches"] {
            for version in [1, 2] {
                let exe = program(&app(name, version), &format!("Mini {name}"));
                let mode = if layout == "default" {
                    "--libraries"
                } else {
                    "--embedded"
                };
                let action = if version == 1 { "--write" } else { "--read" };
                run(
                    &exe,
                    &[mode, action, &key],
                    &log(&format!("{name}-{version}")),
                    40 + version,
                    "",
                );
                println!("PASS {layout} {name} v{version} {action}");
            }
        }

        let reject = |label: &str, file: &str, offset: u64, replacement: &str, error: &str| {
            let dir = work.join(format!("{layout}-{label}"));
            copy_tree(&app("invoice", 1), &dir);
            let contents = if MAC {
                dir.join("Mini invoice.app/Contents")
            } else {
                dir.clone()
            };
            let path = contents.join(file);
            match replacement {
                "omit" => fs::remove_file(path).unwrap(),
                "swap" => {
                    fs::copy(
                        contents.join(file.replace("sum.worker", "tone.worklet")),
                        path,
                    )
                    .unwrap();
                }
                data => {
                    let mut out = File::options().write(true).open(path).unwrap();
                    out.seek(SeekFrom::Start(offset)).unwrap();
                    out.write_all(data.as_bytes()).unwrap();
                }
            }
            run(
                &program(&dir, "Mini invoice"),
                &["--reject"],
                &log(label),
                1,
                error,
            );
            println!("PASS {layout} rejected {label} ({error})");
            fs::remove_dir_all(dir).unwrap();
        };
        for case in PLAN.lines().skip(1) {
            let parts: Vec<_> = case.split('\t').collect();
            if parts[0] == layout {
                reject(
                    parts[1],
                    parts[2],
                    parts[3].parse().unwrap(),
                    parts[4],
                    parts[5],
                );
            }
        }
        if layout != "single" {
            if MAC {
                reject(
                    "app-missing-dylib",
                    "Frameworks/app.image.dylib",
                    0,
                    "omit",
                    "app.image.dylib",
                );
            }
            let worker = if MAC {
                "Frameworks/sum.worker.image.dylib"
            } else if cfg!(windows) {
                "sum.worker.image.dll"
            } else {
                "sum.worker.image.so"
            };
            reject("worker-missing", worker, 0, "omit", "sum.worker.image");
            reject(
                "worker-swapped",
                worker,
                0,
                "swap",
                "differs from the native script manifest",
            );
            reject("worker-corrupt", worker, 0, "!", "sum.worker.image");
        }
    }
}

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app_icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_src = manifest_dir.join("assets").join("app_icon.ico");
    if !icon_src.exists() {
        panic!("Missing icon file: {}", icon_src.display());
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let icon_dst = out_dir.join("app_icon.ico");
    let rc_path = out_dir.join("app_icon.rc");
    let res_path = out_dir.join("app_icon.res");

    fs::copy(&icon_src, &icon_dst).expect("copy app_icon.ico to OUT_DIR");
    fs::write(&rc_path, "1 ICON \"app_icon.ico\"\n").expect("write app_icon.rc");

    let rc_exe = find_rc_exe().expect("Could not locate Windows SDK rc.exe to embed app icon");
    let status = Command::new(&rc_exe)
        .current_dir(&out_dir)
        .args(["/nologo", "/fo", "app_icon.res", "app_icon.rc"])
        .status()
        .unwrap_or_else(|e| panic!("Failed to execute {}: {e}", rc_exe.display()));

    if !status.success() {
        panic!("rc.exe failed with status: {status}");
    }

    // Attach the compiled resource only to the remote_window binary so cdylib/examples stay clean.
    println!("cargo:rustc-link-arg-bin=remote_window={}", res_path.display());
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(output) = Command::new("rc.exe").arg("/?").output() {
        if output.status.success() || !output.stdout.is_empty() || !output.stderr.is_empty() {
            return Some(PathBuf::from("rc.exe"));
        }
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(sdk_dir) = env::var("WindowsSdkDir") {
        roots.push(PathBuf::from(sdk_dir).join("bin"));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));

    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for root in roots {
        if let Some(found) = scan_sdk_bin(&root, arch) {
            candidates.extend(found);
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates.into_iter().next().map(|(_, path)| path)
}

fn scan_sdk_bin(bin_dir: &Path, arch: &str) -> Option<Vec<(String, PathBuf)>> {
    let entries = fs::read_dir(bin_dir).ok()?;
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let rc = path.join(arch).join("rc.exe");
        if rc.is_file() {
            found.push((name, rc));
        }
    }
    Some(found)
}

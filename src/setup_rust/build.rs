use std::env;
use std::path::PathBuf;
use std::process::Command;

include!("../crates/ofd_core/rc_finder.rs");

fn main() {
    println!("cargo:rerun-if-changed=res/setup.rc");
    println!("cargo:rerun-if-changed=res/setup.manifest");
    println!("cargo:rerun-if-changed=res/app.ico");

    for lib in [
        "user32",
        "gdi32",
        "gdiplus",
        "advapi32",
        "shell32",
        "ole32",
        "setupapi",
        "cfgmgr32",
        "msi",
        "shlwapi",
        "comctl32",
        "version",
        "dwmapi",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let res_dir = manifest_dir.join("res");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = res_dir.join("setup.rc");
    let res_out = out_dir.join("setup.res");

    if let Some(rc_exe) = find_rc_exe() {
        let status = Command::new(&rc_exe)
            .args(["/nologo", "/fo"])
            .arg(&res_out)
            .arg(&rc_path)
            .current_dir(&res_dir)
            .status()
            .expect("failed to execute rc.exe");
        if status.success() && res_out.is_file() {
            println!("cargo:rustc-link-arg-bins={}", res_out.display());
            return;
        }
    }
    panic!("rc.exe (Windows SDK) not found or failed compiling setup.rc");
}

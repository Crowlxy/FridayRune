//! Compiles and links Windows PE resources (`app.ico` and `VERSIONINFO`) into `friday.exe`
//! without external build-dependency crates (Rune already links its own application manifest).

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=friday.rc");
    println!("cargo:rerun-if-changed=../../assets/brand/app.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = manifest_dir.join("friday.rc");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let res_path = out_dir.join("friday.res");
        let status = Command::new("rc.exe")
            .arg("/nologo")
            .arg(format!("/fo{}", res_path.display()))
            .arg(&rc_path)
            .current_dir(&manifest_dir)
            .status()
            .expect("failed to invoke rc.exe to compile friday.rc");
        assert!(status.success(), "rc.exe failed with status {status}");
        println!("cargo:rustc-link-arg-bin=friday={}", res_path.display());
    } else {
        let obj_path = out_dir.join("friday.res.o");
        let windres = ["windres", "x86_64-w64-mingw32-windres"]
            .into_iter()
            .find(|tool| {
                Command::new(tool)
                    .arg("--version")
                    .output()
                    .is_ok_and(|o| o.status.success())
            })
            .expect("windres not found in PATH while compiling Windows resources");
        let status = Command::new(windres)
            .args(["-O", "coff", "--target=pe-x86-64", "-i"])
            .arg(&rc_path)
            .arg("-o")
            .arg(&obj_path)
            .current_dir(&manifest_dir)
            .status()
            .expect("failed to invoke windres to compile friday.rc");
        assert!(status.success(), "windres failed with status {status}");
        println!("cargo:rustc-link-arg-bin=friday={}", obj_path.display());
    }
}

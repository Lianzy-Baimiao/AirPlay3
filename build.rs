//! 嵌入 Windows 资源：程序图标、清单（DPI 感知、通用控件 v6）、版本信息。
//! GNU 使用 MinGW 的 windres；MSVC 使用 Windows SDK 的 rc（可通过 AIRPLAY_RC 指定路径）。

use std::path::PathBuf;
use std::process::Command;

fn main() {
    for f in ["build.rs", "assets/app.rc", "assets/app.ico", "assets/app.manifest"] {
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rerun-if-env-changed=AIRPLAY_MINGW_BIN");
    println!("cargo:rerun-if-env-changed=AIRPLAY_RC");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    if target.ends_with("msvc") {
        let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("app.res");
        let rc = std::env::var("AIRPLAY_RC").unwrap_or_else(|_| "rc.exe".into());
        match Command::new(rc).current_dir("assets").arg("/nologo").arg("/fo").arg(&out).arg("app.rc").status() {
            Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
            _ => panic!("Windows SDK rc.exe 不可用，请将其加入 PATH 或设置 AIRPLAY_RC"),
        }
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("app_res.o");
    let bin = std::env::var("AIRPLAY_MINGW_BIN").ok();
    let windres = bin.as_ref().map_or("windres".to_string(), |b| format!("{b}/windres.exe"));
    let mut cmd = Command::new(&windres);
    cmd.current_dir("assets").args(["app.rc", "-O", "coff", "-o"]).arg(&out);
    if let Some(b) = &bin {
        // windres 会调用 gcc 做预处理
        let path = std::env::var("PATH").unwrap_or_default();
        cmd.env("PATH", format!("{b};{path}"));
    }
    match cmd.status() {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
        _ => println!("cargo:warning=windres 不可用，程序将不带图标与清单"),
    }
}

//! Значок и сведения о версии внутри exe.
use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets");
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("app.o");
    let tool = dir.join("../../third_party/llvm-mingw/bin/x86_64-w64-mingw32-windres.exe");
    let ok = Command::new(&tool).current_dir(dir.join("assets")).args(["app.rc", "-O", "coff", "-o"]).arg(&out).status().is_ok_and(|s| s.success());
    if ok {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    } else {
        println!("cargo:warning=значок не встроен: нет {}", tool.display());
    }
}

use std::{env, fs, path::PathBuf};

const DLLS: [&str; 5] = ["avcodec-62.dll", "avformat-62.dll", "avutil-60.dll", "swresample-6.dll", "swscale-9.dll"];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../third_party/ffmpeg");
    let lib = root.join("lib");
    assert!(lib.exists(), "Нет FFmpeg в third_party/ffmpeg. См. README.md, раздел «Сборка».");
    println!("cargo:rustc-link-search=native={}", lib.canonicalize().unwrap().display().to_string().trim_start_matches(r"\\?\"));
    for l in ["avcodec", "avformat", "avutil", "swresample", "swscale"] {
        println!("cargo:rustc-link-lib=dylib={l}");
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", lib.display());

    // Кладём DLL рядом с программой (жёсткая ссылка не занимает места) и в OUT_DIR:
    // cargo добавляет его в PATH при запуске тестов.
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let profile = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(|p| p.parent()).unwrap().to_path_buf();
    println!("cargo:rustc-link-search=native={}", out.display());
    for dir in [profile, out] {
        for d in DLLS {
            let (src, dst) = (root.join("bin").join(d), dir.join(d));
            if !dst.exists() && fs::hard_link(&src, &dst).is_err() {
                fs::copy(&src, &dst).unwrap_or_else(|e| panic!("не удалось скопировать {d}: {e}"));
            }
        }
    }
}

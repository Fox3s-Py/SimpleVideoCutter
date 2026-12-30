#![allow(dead_code)]
//! Тестовые ролики: номер кадра закодирован чёрно-белыми полосами, поэтому кадр опознаётся точно.
use engine::media::Media;
use engine::video::Frame;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

static LOCK: Mutex<()> = Mutex::new(());

pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}
pub fn ffmpeg(args: &[&str]) -> Vec<u8> {
    let o = Command::new(root().join("third_party/ffmpeg/bin/ffmpeg.exe")).args(["-v", "error", "-y"]).args(args).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout
}
pub fn dir() -> PathBuf {
    let d = root().join("target/testmedia");
    std::fs::create_dir_all(&d).unwrap();
    d
}
/// Собирает ролик один раз и дальше берёт готовый.
pub fn make(name: &str, args: &[&str]) -> PathBuf {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let out = dir().join(name);
    if !out.exists() {
        let tmp = dir().join(format!("tmp{}_{name}", std::process::id()));
        let mut a = args.to_vec();
        let t = tmp.to_str().unwrap().to_owned();
        a.push(&t);
        ffmpeg(&a);
        if std::fs::rename(&tmp, &out).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    out
}
pub fn bars(fps: &str) -> String {
    format!("color=c=black:s=320x64:r={fps},format=yuv420p,geq=lum='if(bitand(N\\,pow(2\\,floor(X/20)))\\,235\\,16)':cb=128:cr=128")
}
pub fn number(f: &Frame) -> i64 {
    let k = f.av.w() as usize / 16;
    let (p, l) = f.av.plane(0, f.av.h() as usize).unwrap();
    let row = f.av.h() as usize / 2;
    (0..16).map(|i| ((p[row * l + i * k + k / 2] > 125) as i64) << i).sum()
}
pub fn open(p: &Path) -> Arc<Media> {
    engine::ff::init();
    Arc::new(Media::open(p, 1).unwrap())
}
/// Повторяемая псевдослучайность без зависимостей.
pub struct Rng(pub u64);
impl Rng {
    pub fn below(&mut self, n: i64) -> i64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as i64
    }
}

pub fn h264(name: &str, fps: &str, secs: &str, extra: &[&str]) -> PathBuf {
    let b = bars(fps);
    let mut a = vec!["-f", "lavfi", "-i", &b, "-f", "lavfi", "-i", "sine=f=440:r=48000", "-t", secs, "-c:v", "libx264", "-preset", "veryfast", "-g", "250", "-bf", "3", "-c:a", "aac"];
    a.extend(extra);
    make(name, &a)
}

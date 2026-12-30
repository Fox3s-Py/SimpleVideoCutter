//! Сохранение проекта: обычный JSON. Сами видео не копируются, хранятся пути.
use crate::media::Media;
use crate::model::*;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
struct Doc {
    version: u32,
    media: Vec<(u32, PathBuf)>,
    timeline: Timeline,
}

pub fn save(path: &Path, tl: &Timeline, pool: &Pool) -> Result<()> {
    let used: Ids = tl.clips().map(|(_, c)| c.media).collect();
    let media = pool.values().filter(|m| used.contains(&m.id)).map(|m| (m.id, m.path.clone())).collect();
    let text = serde_json::to_string_pretty(&Doc { version: 1, media, timeline: tl.clone() })?;
    // Сначала рядом, потом подмена: сбой посреди записи не испортит старый проект.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).with_context(|| format!("Не удалось записать {}", path.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("Не удалось записать {}", path.display()))?;
    Ok(())
}

/// Возвращает проект и список файлов, которых больше нет на месте.
pub fn load(path: &Path) -> Result<(Timeline, Pool, Vec<PathBuf>)> {
    let text = std::fs::read_to_string(path).with_context(|| format!("Не удалось прочитать {}", path.display()))?;
    let d: Doc = serde_json::from_str(&text).context("Файл проекта повреждён")?;
    if d.version != 1 {
        bail!("Проект сделан в более новой версии программы");
    }
    let (mut pool, mut missing) = (Pool::new(), vec![]);
    for (id, p) in d.media {
        // Проект могли перенести вместе с видео: ищем и рядом с ним.
        let near = path.parent().zip(p.file_name()).map(|(d, n)| d.join(n));
        match [Some(p.clone()), near].into_iter().flatten().find_map(|p| Media::open(&p, id).ok()) {
            Some(m) => {
                pool.insert(id, Arc::new(m));
            }
            None => missing.push(p),
        }
    }
    let mut tl = d.timeline;
    let durs: std::collections::HashMap<u32, i64> = pool.iter().map(|(k, m)| (*k, m.dur)).collect();
    if let Err(e) = tl.check(&|m| durs.get(&m).copied().unwrap_or(i64::MAX / 4)) {
        bail!("Файл проекта повреждён: {e}");
    }
    tl.next_id = tl.next_id.max(tl.clips().map(|(_, c)| c.id.max(c.link) + 1).max().unwrap_or(1));
    Ok((tl, pool, missing))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broken_files_are_reported_not_opened() {
        let d = std::env::temp_dir().join(format!("vc_proj_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.vcproj");
        // Файла с видео нет: монтаж всё равно открывается, а пропажа названа.
        let mut t = Timeline { mark_in: Some(5), ..Default::default() };
        t.video.push(Clip { id: 1, link: 1, media: 7, stream: 0, start: 0, dur: 100, src: 5, gain: 0.0 });
        t.next_id = 2;
        std::fs::write(&p, serde_json::to_string(&Doc { version: 1, media: vec![(7, "Z:/нет.mp4".into())], timeline: t.clone() }).unwrap()).unwrap();
        let (u, pool, missing) = load(&p).unwrap();
        assert!(u == t && pool.is_empty() && missing.len() == 1);
        for bad in ["", "{", r#"{"version":9,"media":[],"timeline":{}}"#, r#"{"version":1,"media":[],"timeline":{"video":[{"id":1,"link":1,"media":1,"stream":0,"start":0,"dur":-5,"src":0}],"next_id":2}}"#] {
            std::fs::write(&p, bad).unwrap();
            assert!(load(&p).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}

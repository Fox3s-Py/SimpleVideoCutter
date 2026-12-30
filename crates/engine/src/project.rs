//! Сохранение проекта: обычный JSON. Сами видео не копируются, хранятся пути.
use crate::media::Media;
use crate::model::*;
use crate::time::SEC;
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
struct Doc {
    version: u32,
    media: Vec<(u32, PathBuf)>,
    timeline: Timeline,
}

/// Файлы, которых сейчас нет на месте. Пути помним: диск могут подключить позже.
pub type Lost = BTreeMap<u32, PathBuf>;

pub fn save(path: &Path, tl: &Timeline, pool: &Pool, lost: &Lost) -> Result<()> {
    let used: Ids = tl.clips().map(|(_, c)| c.media).collect();
    let all = pool.values().map(|m| (m.id, m.path.clone())).chain(lost.iter().map(|(k, p)| (*k, p.clone())));
    let media = all.filter(|(k, _)| used.contains(k)).collect();
    let text = serde_json::to_string_pretty(&Doc { version: 1, media, timeline: tl.clone() })?;
    // Сначала рядом, потом подмена: сбой посреди записи не испортит старый проект.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).with_context(|| format!("Не удалось записать {}", path.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("Не удалось записать {}", path.display()))?;
    Ok(())
}

pub struct Loaded {
    pub tl: Timeline,
    pub pool: Pool,
    pub lost: Lost,
    /// Файлы, которые стали короче, чем были при монтаже.
    pub shorter: Vec<String>,
}

/// `next` выдаёт номера файлов. Они не должны повторяться за всё время работы программы: по ним
/// различаются открытые декодеры, кадры в памяти и миниатюры.
pub fn load(path: &Path, next: &dyn Fn() -> u32) -> Result<Loaded> {
    let text = std::fs::read_to_string(path).with_context(|| format!("Не удалось прочитать {}", path.display()))?;
    let d: Doc = serde_json::from_str(&text).context("Файл проекта повреждён")?;
    if d.version != 1 {
        bail!("Проект сделан в более новой версии программы");
    }
    let mut tl = d.timeline;
    tl.check(&|_| i64::MAX / 4).map_err(|e| anyhow!("Файл проекта повреждён: {e}"))?;
    let (mut pool, mut lost, mut ids) = (Pool::new(), Lost::new(), BTreeMap::new());
    for (old, p) in d.media {
        let id = next();
        ids.insert(old, id);
        // Проект могли перенести вместе с видео: ищем и рядом с ним.
        let near = path.parent().zip(p.file_name()).map(|(d, n)| d.join(n));
        match [Some(p.clone()), near].into_iter().flatten().find_map(|p| Media::open(&p, id).ok()) {
            Some(m) => {
                pool.insert(id, Arc::new(m));
            }
            None => {
                lost.insert(id, p);
            }
        }
    }
    let unknown = next();
    tl.remap_media(&|m| ids.get(&m).copied().unwrap_or(unknown));
    let short: Ids = tl.clips().filter(|(_, c)| pool.get(&c.media).is_some_and(|m| c.src + c.dur > m.dur + SEC)).map(|(_, c)| c.media).collect();
    let shorter = short.iter().map(|m| pool[m].name.clone()).collect();
    tl.next_id = tl.next_id.max(tl.clips().map(|(_, c)| c.id.max(c.link) + 1).max().unwrap_or(1));
    Ok(Loaded { tl, pool, lost, shorter })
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
        let next = || 40;
        let l = load(&p, &next).unwrap();
        assert!(l.pool.is_empty() && l.tl.video[0].media == 40 && l.tl.mark_in == t.mark_in);
        // Путь не теряется и после пересохранения без файла.
        save(&p, &l.tl, &l.pool, &l.lost).unwrap();
        assert_eq!(load(&p, &next).unwrap().lost[&40], PathBuf::from("Z:/нет.mp4"));
        for bad in ["", "{", r#"{"version":9,"media":[],"timeline":{}}"#, r#"{"version":1,"media":[],"timeline":{"video":[{"id":1,"link":1,"media":1,"stream":0,"start":0,"dur":-5,"src":0}],"next_id":2}}"#] {
            std::fs::write(&p, bad).unwrap();
            assert!(load(&p, &next).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}

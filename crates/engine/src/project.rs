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

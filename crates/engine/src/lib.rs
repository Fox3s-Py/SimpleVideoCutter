//! Движок видеоредактора: чтение файлов, монтажная модель, звук, воспроизведение, экспорт.
//! Ничего не знает об интерфейсе.
pub mod audio;
pub mod demux;
pub mod dsp;
pub mod export;
pub mod ff;
pub mod frames;
pub mod media;
pub mod mixer;
pub mod model;
pub mod player;
pub mod project;
pub mod thumbs;
pub mod time;
pub mod video;
pub mod wave;

pub use anyhow::{Error, Result};

#![windows_subsystem = "windows"]
mod app;
mod export_ui;
mod glass;
mod mixer_ui;
#[cfg(feature = "robot")]
mod robot;
mod theme;
mod timeline;
mod view;
mod win;

use eframe::egui;

fn main() -> eframe::Result {
    engine::ff::init();
    let args = std::env::args_os().skip(1).map(std::path::PathBuf::from).collect();
    let mut opt = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("SimpleVideoCutter").with_inner_size([1440.0, 860.0]).with_min_inner_size([1000.0, 620.0]).with_drag_and_drop(true).with_icon(egui::IconData { rgba: include_bytes!("../assets/icon64.rgba").to_vec(), width: 64, height: 64 }).with_maximized(std::env::var_os("VC_SIZE").is_none()),
        renderer: eframe::Renderer::Glow,
        clipboard_shortcuts: false,
        ..Default::default()
    };
    if let Some(s) = std::env::var("VC_SIZE").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse::<f32>().ok()?]))) {
        opt.viewport = opt.viewport.with_inner_size(s);
    }
    let r = eframe::run_native("SimpleVideoCutter", opt, Box::new(|cc| Ok(Box::new(app::App::new(cc, args)))));
    if let Err(e) = &r {
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("SimpleVideoCutter").set_description(format!("Не удалось запустить программу: {e}")).show();
    }
    r
}

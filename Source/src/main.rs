#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod browse;
mod cache;
mod catalog;
mod file_depth;
mod import;
mod language;
mod memory;
mod preferences;
mod preview;
mod preview_disk;
mod shortcuts;
mod source;
mod source_io;
mod theme;
mod ui;
mod viewer;
mod workers;

use eframe::egui;

const MIN_WINDOW_SIZE: [f32; 2] = [520.0, 360.0];

fn main() -> eframe::Result {
    #[cfg(any(target_os = "macos", windows))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-installation")) {
        import::check_installation()
            .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
        println!(
            "ImageSort {} opened its import journal.",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }

    let icon = image::load_from_memory_with_format(
        include_bytes!("../assets/imagesort.ico"),
        image::ImageFormat::Ico,
    )
    .expect("The bundled ImageSort icon is valid")
    .into_rgba8();
    let icon = std::sync::Arc::new(egui::IconData {
        width: icon.width(),
        height: icon.height(),
        rgba: icon.into_raw(),
    });
    let viewport = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_inner_size([1080.0, 760.0])
        .with_min_inner_size(MIN_WINDOW_SIZE)
        .with_icon(icon.clone());
    #[cfg(target_os = "linux")]
    let viewport = viewport.with_app_id(env!("CARGO_PKG_NAME"));
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "ImageSort",
        options,
        Box::new(move |creation| Ok(Box::new(app::ImageSort::new(creation, &icon)))),
    )
}

#[test]
fn enables_a_native_wgpu_backend() {
    assert!(!wgpu::Instance::enabled_backend_features().is_empty());
    #[cfg(target_os = "macos")]
    assert!(wgpu::Instance::enabled_backend_features().contains(wgpu::Backends::METAL));
}

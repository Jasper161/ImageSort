use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Pos2, Rect};

use crate::import::FolderKind;
use crate::language::Language;
use crate::ui as chrome;

#[cfg(target_os = "linux")]
mod wayland;

#[derive(Default)]
pub(super) struct FolderDrop {
    hovered: Option<PathBuf>,
    is_directory: bool,
    #[cfg(target_os = "linux")]
    wayland: Option<wayland::DropListener>,
}

impl FolderDrop {
    pub(super) fn new(_creation: &eframe::CreationContext<'_>) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            wayland: wayland::DropListener::attach(_creation),
            ..Self::default()
        }
    }

    pub(super) fn update(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        occupied: [bool; 2],
        destination_enabled: bool,
        accept_drops: bool,
    ) -> (bool, Option<(FolderKind, PathBuf)>) {
        #[cfg(target_os = "linux")]
        if let Some(wayland) = &self.wayland {
            let (hovered, dropped) = wayland.take();
            if !accept_drops {
                return (false, None);
            }
            let (position, dropped) = match dropped {
                Some((position, path)) if path.is_dir() => (Some(position), Some(path)),
                _ => (hovered, None),
            };
            let Some([x, y]) = position else {
                return (false, None);
            };
            // Wayland positions already use logical pixels. Convert only for egui's UI zoom.
            let position = egui::pos2(x as f32, y as f32) / ctx.zoom_factor();
            return Self::show(ctx, Some(position), dropped, occupied, destination_enabled);
        }

        if !accept_drops {
            return (false, None);
        }
        self.handle(
            ctx,
            || cursor_position(ctx, frame),
            occupied,
            destination_enabled,
        )
    }

    fn handle(
        &mut self,
        ctx: &egui::Context,
        cursor: impl FnOnce() -> Option<Pos2>,
        occupied: [bool; 2],
        destination_enabled: bool,
    ) -> (bool, Option<(FolderKind, PathBuf)>) {
        let (changed, dropped) = ctx.input_mut(|input| {
            let hovered = match input.raw.hovered_files.as_slice() {
                [folder] => folder.path.as_deref(),
                _ => None,
            };
            let changed = (hovered != self.hovered.as_deref()).then(|| hovered.map(PathBuf::from));
            let dropped = std::mem::take(&mut input.raw.dropped_files);
            (changed, dropped)
        });
        if let Some(hovered) = changed {
            self.is_directory = hovered.as_ref().is_some_and(|path| path.is_dir());
            self.hovered = hovered;
        }
        let dropped = match dropped.as_slice() {
            [folder] => folder.path.as_ref().filter(|path| path.is_dir()).cloned(),
            _ => None,
        };
        if !self.is_directory && dropped.is_none() {
            return (false, None);
        }

        // Win32 and X11 drags don't deliver regular pointer-move events.
        if dropped.is_none() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        Self::show(ctx, cursor(), dropped, occupied, destination_enabled)
    }

    fn show(
        ctx: &egui::Context,
        cursor: Option<Pos2>,
        dropped: Option<PathBuf>,
        occupied: [bool; 2],
        destination_enabled: bool,
    ) -> (bool, Option<(FolderKind, PathBuf)>) {
        let screen = ctx.screen_rect();
        let area = screen.shrink(18.0);
        let mid = area.center().x;
        let zones = [
            Rect::from_min_max(area.min, egui::pos2(mid - 6.0, area.bottom())),
            Rect::from_min_max(egui::pos2(mid + 6.0, area.top()), area.max),
        ];
        let enabled = [true, destination_enabled];
        let target = cursor.and_then(|pos| zones.iter().position(|zone| zone.contains(pos)));
        if let Some(path) = dropped {
            let selection = target
                .filter(|&i| enabled[i])
                .map(|i| ([FolderKind::Source, FolderKind::Destination][i], path));
            return (false, selection);
        }

        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("folder-drop"),
        ));
        let colors = chrome::palette(ctx);
        let language = Language::current(ctx);
        painter.rect_filled(screen, 0, chrome::translucent(colors.viewer, 220));
        for (i, title) in [
            language.text("Source", "Quelle"),
            language.text("Destination", "Ziel"),
        ]
        .into_iter()
        .enumerate()
        {
            let hovered = enabled[i] && target == Some(i);
            let suggested = enabled[i] && !occupied[i] && occupied[1 - i];
            let (fill, stroke) = if hovered {
                (
                    colors.button_active,
                    egui::Stroke::new(3.0_f32, colors.accent),
                )
            } else if suggested {
                (colors.selected, egui::Stroke::new(2.0_f32, colors.accent))
            } else {
                (colors.panel, egui::Stroke::new(1.0_f32, colors.border))
            };
            let zone = zones[i];
            painter.rect(zone, 12, fill, stroke, egui::StrokeKind::Inside);
            painter.text(
                zone.center() - egui::vec2(0.0, 12.0),
                egui::Align2::CENTER_CENTER,
                title,
                egui::FontId::proportional(22.0),
                if enabled[i] {
                    colors.text
                } else {
                    colors.muted
                },
            );
            let hint = if !enabled[i] {
                language.text("Import unavailable", "Import nicht verfügbar")
            } else if occupied[i] {
                language.text("Replace folder", "Ordner ersetzen")
            } else {
                language.text("Drop folder here", "Ordner hier ablegen")
            };
            painter.text(
                zone.center() + egui::vec2(0.0, 14.0),
                egui::Align2::CENTER_CENTER,
                hint,
                egui::FontId::proportional(13.0),
                colors.muted,
            );
        }
        (true, None)
    }
}

fn cursor_position(ctx: &egui::Context, frame: &eframe::Frame) -> Option<Pos2> {
    let (x, y) = native_cursor_position(frame)?;
    let pixels_per_point = ctx.pixels_per_point();
    Some(egui::pos2(
        x as f32 / pixels_per_point,
        y as f32 / pixels_per_point,
    ))
}

#[cfg(windows)]
fn native_cursor_position(frame: &eframe::Frame) -> Option<(i32, i32)> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let RawWindowHandle::Win32(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    let mut point = POINT::default();
    // The frame owns the live HWND, and both calls write to a stack-local POINT.
    let ok = unsafe {
        GetCursorPos(&mut point) != 0 && ScreenToClient(handle.hwnd.get() as _, &mut point) != 0
    };
    ok.then_some((point.x, point.y))
}

#[cfg(target_os = "linux")]
fn native_cursor_position(frame: &eframe::Frame) -> Option<(i32, i32)> {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use std::sync::OnceLock;
    use x11_dl::xlib::Xlib;

    let RawWindowHandle::Xlib(window) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    let RawDisplayHandle::Xlib(display) = frame.display_handle().ok()?.as_raw() else {
        return None;
    };
    let display = display.display?;
    static XLIB: OnceLock<Option<Xlib>> = OnceLock::new();
    let xlib = XLIB.get_or_init(|| Xlib::open().ok()).as_ref()?;
    let (mut root, mut child, mut root_x, mut root_y, mut x, mut y, mut mask) = Default::default();
    // The frame owns the X11 handles, and XQueryPointer writes to stack-local outputs.
    let ok = unsafe {
        (xlib.XQueryPointer)(
            display.as_ptr().cast(),
            window.window,
            &mut root,
            &mut child,
            &mut root_x,
            &mut root_y,
            &mut x,
            &mut y,
            &mut mask,
        )
    };
    (ok != 0).then_some((x, y))
}

#[cfg(target_os = "macos")]
fn native_cursor_position(frame: &eframe::Frame) -> Option<(i32, i32)> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "C" {
        fn imagesort_cursor(view: *mut std::ffi::c_void, x: *mut i32, y: *mut i32) -> bool;
    }
    let RawWindowHandle::AppKit(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    let (mut x, mut y) = (0, 0);
    // Called on the UI thread while the frame owns the NSView.
    unsafe { imagesort_cursor(handle.ns_view.as_ptr(), &mut x, &mut y) }.then_some((x, y))
}

#[test]
fn dragging_folders_highlights_the_free_side_and_allows_replacement() {
    use std::cell::RefCell;

    let fixture = tempfile::tempdir().unwrap();
    let directory = fixture.path().to_owned();
    let file = directory.join("photo.jpg");
    std::fs::write(&file, []).unwrap();

    let ctx = egui::Context::default();
    let drag = RefCell::new(FolderDrop::default());
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 400.0));
    let draw = |hovered: Option<PathBuf>, dropped: Option<PathBuf>, x| {
        let mut selection = None;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen),
                hovered_files: hovered
                    .map(|path| egui::HoveredFile {
                        path: Some(path),
                        ..Default::default()
                    })
                    .into_iter()
                    .collect(),
                dropped_files: dropped
                    .map(|path| egui::DroppedFile {
                        path: Some(path),
                        ..Default::default()
                    })
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
            |ctx| {
                selection = drag
                    .borrow_mut()
                    .handle(ctx, || Some(egui::pos2(x, 200.0)), [true, false], true)
                    .1;
            },
        );
        (output, selection)
    };

    let (output, _) = draw(Some(directory.clone()), None, 300.0);
    let selected = output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Rect(rect) if rect.fill == chrome::palette(&ctx).selected => Some(rect.rect),
        _ => None,
    });
    assert!(selected.is_some_and(|rect| rect.center().x > screen.center().x));

    let (output, _) = draw(None, None, 300.0);
    assert!(output.shapes.is_empty());
    let (output, _) = draw(Some(file.clone()), None, 450.0);
    assert!(output.shapes.is_empty());
    assert!(draw(None, Some(file), 450.0).1.is_none());
    assert!(draw(None, Some(directory.clone()), 300.0).1.is_none());
    assert!(
        draw(None, Some(directory.clone()), 150.0).1
            == Some((FolderKind::Source, directory.clone()))
    );
    assert!(
        draw(None, Some(directory.clone()), 450.0).1 == Some((FolderKind::Destination, directory))
    );
}

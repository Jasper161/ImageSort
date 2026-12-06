use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use smithay_clipboard::{DataDevice, FileDrag};
use url::Url;

type Position = [f64; 2];
type DroppedFolder = (Position, PathBuf);

#[derive(Default)]
struct Pending {
    hovered: Option<Position>,
    dropped: Option<DroppedFolder>,
}

pub(super) struct DropListener(Arc<Mutex<Pending>>);

impl DropListener {
    pub(super) fn attach(creation: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawDisplayHandle::Wayland(display) = creation.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(window) = creation.window_handle().ok()?.as_raw() else {
            return None;
        };
        let device = DataDevice::for_display(display.display)?;
        let pending = Arc::new(Mutex::new(Pending::default()));
        let events = pending.clone();
        let ctx = creation.egui_ctx.clone();
        device
            .listen_for_files(window.surface, move |event| {
                {
                    let mut events = events.lock().unwrap();
                    match event {
                        FileDrag::Hovered(position) => events.hovered = Some(position),
                        FileDrag::Left => events.hovered = None,
                        FileDrag::Dropped { position, uri_list } => {
                            events.hovered = None;
                            events.dropped = local_path(&uri_list).map(|path| (position, path));
                        }
                    }
                }
                ctx.request_repaint();
            })
            .ok()?;
        Some(Self(pending))
    }

    pub(super) fn take(&self) -> (Option<Position>, Option<DroppedFolder>) {
        let mut pending = self.0.lock().unwrap();
        (pending.hovered, pending.dropped.take())
    }
}

fn local_path(uri_list: &[u8]) -> Option<PathBuf> {
    let mut files = std::str::from_utf8(uri_list)
        .ok()?
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let file = files.next()?;
    if !file.get(..6)?.eq_ignore_ascii_case("file:/") {
        return None;
    }
    let url = Url::parse(file).ok()?;
    if files.next().is_some() || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let path = url.to_file_path().ok()?;
    (!path.as_os_str().as_encoded_bytes().contains(&0)).then_some(path)
}

#[test]
fn a_drop_accepts_one_local_path_and_preserves_its_native_name() {
    use std::os::unix::ffi::OsStrExt;

    let path = local_path(b"# comment\r\nfile:///media/Test%20card/%FF\r\n").unwrap();
    assert_eq!(path.as_os_str().as_bytes(), b"/media/Test card/\xff");
    for rejected in [
        "file://remote/card",
        "file:relative",
        "https://example.com/card",
        "file:///card\r\nfile:///other\r\n",
        "file:///card%00",
    ] {
        assert!(local_path(rejected.as_bytes()).is_none(), "{rejected}");
    }
}

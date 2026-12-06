use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use crossbeam_channel::{Receiver, bounded};
use eframe::egui::{self, ColorImage};

use crate::browse::OriginalFile;
use crate::catalog::Kind;
use crate::import::{Folder, save_copy};
use crate::language::Language;
use crate::preview::{Representation, decode_current};

#[derive(Clone, Copy)]
pub(super) enum PhotoAction {
    Copy,
    Save,
    Reveal,
}

pub(super) struct PhotoTask {
    pub result: Receiver<Result<Option<ColorImage>, String>>,
    pub modal: bool,
}

impl PhotoTask {
    pub fn start(
        action: PhotoAction,
        file: OriginalFile,
        source: Option<Folder>,
        language: Language,
        ram_saving: bool,
        ctx: egui::Context,
        frame: &eframe::Frame,
    ) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let wayland = if matches!(action, PhotoAction::Copy) {
            wayland_clipboard(frame, language)?
        } else {
            None
        };
        let dialog = matches!(action, PhotoAction::Save).then(|| {
            let dialog = rfd::FileDialog::new()
                .set_parent(frame)
                .set_title(language.text("Save photo as", "Foto speichern unter"))
                .set_file_name(file.file.name().to_string_lossy());
            match file.file.kind {
                Kind::Jpeg => dialog.add_filter("JPEG", &["jpg", "jpeg"]),
                Kind::Raw => {
                    let extension = file.file.relative.extension().expect("RAW file extension");
                    dialog.add_filter("RAW", &[extension.to_string_lossy().to_ascii_lowercase()])
                }
            }
        });
        let modal = dialog.is_some();
        let (sender, result) = bounded(1);
        thread::Builder::new()
            .name("photo-action".into())
            .spawn(move || {
                let output = match action {
                    PhotoAction::Copy => {
                        copy_image(&file, language, ram_saving).and_then(|image| {
                            #[cfg(target_os = "linux")]
                            if let Some(clipboard) = wayland {
                                return copy_wayland_png(&clipboard, &image)
                                    .map(|()| None)
                                    .map_err(|error| {
                                        format!(
                                            "{} {error}",
                                            language.text(
                                                "Could not copy the photo.",
                                                "Foto konnte nicht kopiert werden."
                                            )
                                        )
                                    });
                            }
                            Ok(Some(image))
                        })
                    }
                    PhotoAction::Save => dialog
                        .and_then(|dialog| dialog.save_file())
                        .map_or(Ok(None), |path| {
                            save_image(&file, source.as_ref(), path, language).map(|()| None)
                        }),
                    PhotoAction::Reveal => file
                        .verified_path()
                        .and_then(|path| reveal(&path, language))
                        .map(|()| None)
                        .map_err(|error| {
                            format!(
                                "{} {error}",
                                language.text(
                                    "Could not open the file location.",
                                    "Speicherort konnte nicht geöffnet werden."
                                )
                            )
                        }),
                };
                let _ = sender.try_send(output);
                ctx.request_repaint();
            })?;
        Ok(Self { result, modal })
    }
}

#[cfg(target_os = "linux")]
fn wayland_clipboard(
    frame: &eframe::Frame,
    language: Language,
) -> io::Result<Option<smithay_clipboard::DataDevice>> {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    let Ok(handle) = frame.display_handle() else {
        return Ok(None);
    };
    match handle.as_raw() {
        RawDisplayHandle::Wayland(display) => {
            smithay_clipboard::DataDevice::for_display(display.display)
                .map(Some)
                .ok_or_else(|| {
                    io::Error::other(language.text(
                        "Wayland clipboard is unavailable.",
                        "Wayland-Zwischenablage ist nicht verfügbar.",
                    ))
                })
        }
        _ => Ok(None),
    }
}

#[cfg(target_os = "linux")]
fn copy_wayland_png(
    clipboard: &smithay_clipboard::DataDevice,
    image: &ColorImage,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, image.width() as u32, image.height() as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(bytemuck::cast_slice(&image.pixels))?;
    writer.finish()?;
    clipboard.store_png(bytes)
}

fn copy_image(
    file: &OriginalFile,
    language: Language,
    ram_saving: bool,
) -> Result<ColorImage, String> {
    const MAX_JPEG_BYTES: u64 = 48 << 20;
    if file.file.len > MAX_JPEG_BYTES {
        return Err(language
            .text(
                "This JPEG is too large for the clipboard. Use Save as… to save the file.",
                "Das JPEG ist zu groß für die Zwischenablage. Verwende „Speichern unter…“.",
            )
            .into());
    }
    let mut jpeg = Vec::with_capacity(file.file.len as usize);
    file.write_to(&mut jpeg).map_err(|error| {
        format!(
            "{} {error}",
            language.text(
                "Could not read the JPEG.",
                "JPEG konnte nicht gelesen werden."
            )
        )
    })?;
    let preview =
        decode_current(&jpeg, Representation::Detail, ram_saving, || true).map_err(|error| {
            format!(
                "{} {error}",
                language.text(
                    "Could not open the JPEG for the clipboard.",
                    "JPEG konnte nicht für die Zwischenablage geöffnet werden."
                )
            )
        })?;
    Ok(Arc::unwrap_or_clone(preview.image))
}

fn save_image(
    file: &OriginalFile,
    source: Option<&Folder>,
    mut path: PathBuf,
    language: Language,
) -> Result<(), String> {
    let original_extension = file
        .file
        .relative
        .extension()
        .expect("photo file extension");
    if path.extension().is_none() {
        path.set_extension(original_extension);
    }
    let extension = path.extension();
    match file.file.kind {
        Kind::Jpeg if extension.and_then(Kind::from_extension) != Some(Kind::Jpeg) => {
            return Err(language
                .text(
                    "Use the .jpg or .jpeg file extension.",
                    "Verwende die Dateiendung .jpg oder .jpeg.",
                )
                .into());
        }
        Kind::Raw if !extension.is_some_and(|ext| ext.eq_ignore_ascii_case(original_extension)) => {
            return Err(match language {
                Language::English => format!(
                    "Use the .{} file extension.",
                    original_extension.to_string_lossy()
                ),
                Language::German => format!(
                    "Verwende die Dateiendung .{}.",
                    original_extension.to_string_lossy()
                ),
            });
        }
        _ => {}
    }
    save_copy(
        file.root(),
        source,
        &path,
        language,
        file.file.len,
        |output| file.write_to(output),
    )
    .map_err(|error| {
        format!(
            "{} {error}",
            language.text(
                "Could not save the photo.",
                "Foto konnte nicht gespeichert werden."
            )
        )
    })
}

#[cfg(windows)]
fn shell_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};

    let mut wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        match prefix.kind() {
            Prefix::VerbatimDisk(_) => {
                wide.drain(..4);
            }
            Prefix::VerbatimUNC(_, _) => {
                wide.drain(2..8);
            }
            _ => {}
        }
    }
    wide
}

#[cfg(windows)]
fn reveal(path: &Path, language: Language) -> io::Result<()> {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName};

    let check = |status: i32| {
        if status < 0 {
            Err(io::Error::other(format!(
                "{} 0x{:08X}.",
                language.text("Windows Explorer reported", "Windows Explorer meldet"),
                status as u32
            )))
        } else {
            Ok(())
        }
    };
    let path = shell_path(path);
    // Use a COM apartment on this worker and free the shell item after selection.
    unsafe {
        check(CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32))?;
        let mut item = null_mut();
        let result = check(SHParseDisplayName(
            path.as_ptr(),
            null_mut(),
            &mut item,
            0,
            null_mut(),
        ))
        .and_then(|()| check(SHOpenFolderAndSelectItems(item, 0, null(), 0)));
        CoTaskMemFree(item.cast());
        CoUninitialize();
        result
    }
}

#[cfg(target_os = "macos")]
fn reveal(path: &Path, language: Language) -> io::Result<()> {
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "{} {status}",
            language.text("Finder reported", "Finder meldet")
        )));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn reveal(path: &Path, language: Language) -> io::Result<()> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::other(language.text("Folder missing", "Ordner fehlt")))?;
    let status = std::process::Command::new("xdg-open")
        .arg(folder)
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "{} {status}.",
            language.text("The file manager reported", "Der Dateimanager meldet")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use crate::browse::Browser;
    use crate::catalog::SourceFile;
    use crate::source::file_identity;

    use super::*;

    #[test]
    fn the_context_actions_use_the_original_pixels_and_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("card");
        let destination = temp.path().join("export");
        fs::create_dir(&card).unwrap();
        fs::create_dir(&destination).unwrap();
        let relative = PathBuf::from("Urlaub, Küste.JPG");
        let original = card.join(&relative);
        let jpeg = crate::preview::tests::jpeg_fixture();
        fs::write(&original, &jpeg).unwrap();
        let handle = fs::File::open(&original).unwrap();
        let metadata = handle.metadata().unwrap();
        let file = SourceFile {
            relative,
            kind: Kind::Jpeg,
            len: metadata.len(),
            modified: metadata.modified().unwrap(),
            identity: file_identity(&handle).unwrap(),
        };
        drop(handle);
        let mut folder = Folder::read(&card).unwrap();
        folder.fixed_source = true;
        let browser = Browser::start(
            folder.path.clone(),
            Some(folder.identity),
            egui::Context::default(),
            None,
        )
        .unwrap();
        let photo = browser.original(file);
        let language = Language::default();
        assert_eq!(
            copy_image(&photo, language, false).unwrap().size,
            [640, 320]
        );
        assert_eq!(
            photo.verified_path().unwrap(),
            fs::canonicalize(&original).unwrap()
        );

        save_image(&photo, Some(&folder), destination.join("Kopie"), language).unwrap();
        let exported = destination.join("Kopie.JPG");
        assert_eq!(fs::read(&exported).unwrap(), jpeg);
        assert!(save_image(&photo, Some(&folder), exported.clone(), language).is_err());
        assert!(save_image(&photo, Some(&folder), card.join("new.jpg"), language).is_err());
        assert_eq!(fs::read(&exported).unwrap(), jpeg);
        assert_eq!(fs::read(&original).unwrap(), jpeg);
        assert!(!card.join("new.jpg").exists());

        let interrupted = destination.join("interrupt.jpg");
        let result = save_copy(
            &folder.path,
            Some(&folder),
            &interrupted,
            language,
            b"partial".len() as u64,
            |output| {
                output.write_all(b"partial")?;
                Err(io::Error::other("simulated source removal"))
            },
        );
        assert!(result.is_err());
        assert!(!interrupted.exists());
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn explorer_receives_native_drive_and_unc_names() {
        for (source, wanted) in [
            (
                r"\\?\D:\DCIM\Urlaub, Küste.JPG",
                r"D:\DCIM\Urlaub, Küste.JPG",
            ),
            (r"\\?\UNC\host\photos\Bild.JPG", r"\\host\photos\Bild.JPG"),
        ] {
            let wide = shell_path(Path::new(source));
            assert_eq!(wide.last(), Some(&0));
            assert_eq!(String::from_utf16(&wide[..wide.len() - 1]).unwrap(), wanted);
        }
    }
}

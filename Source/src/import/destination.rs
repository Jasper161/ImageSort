use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Component, Path};

use super::model::{Folder, Member, Stamp};
use crate::catalog::SourceFile;
use crate::language::Language;
use crate::source::file_identity;

#[cfg(target_os = "linux")]
#[path = "destination_linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "destination_windows.rs"]
mod platform;

#[cfg(windows)]
pub use platform::is_ntfs;
pub use platform::{Destination, Parent, is_fixed, is_local};

const SPACE_HEADROOM: u64 = 16 * 1024 * 1024;

pub(super) fn check_capacity(available: u64, required: u64) -> io::Result<()> {
    if available
        .checked_sub(SPACE_HEADROOM)
        .is_some_and(|usable| usable >= required)
    {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::FileTooLarge,
        "The destination has insufficient space for the remaining bytes and 16 MiB of free space",
    ))
}

impl Destination {
    pub(crate) fn published_file(&self, member: &Member) -> io::Result<SourceFile> {
        let stage = member
            .stage
            .as_ref()
            .filter(|_| member.published)
            .ok_or_else(|| io::Error::other("The import has no published output"))?;
        let directory = stage
            .output
            .parent()
            .ok_or_else(|| io::Error::other("Invalid output path"))?;
        let name = stage
            .output
            .file_name()
            .ok_or_else(|| io::Error::other("Invalid output name"))?;
        let parent = self.parent(directory, false)?;
        if parent.identity()? != stage.parent {
            return Err(io::Error::other("The import folder was replaced"));
        }
        let file = parent.read(Path::new(name))?;
        let owner = Stamp::read(&file)?;
        if stage.owner.as_ref() != Some(&owner) {
            return Err(io::Error::other("The imported file was replaced"));
        }
        let metadata = file.metadata()?;
        Ok(SourceFile {
            relative: stage.output.clone(),
            kind: member.source.kind,
            len: metadata.len(),
            modified: metadata.modified()?,
            identity: file_identity(&file)?,
        })
    }
}

pub fn save_copy(
    source_path: &Path,
    source: Option<&Folder>,
    path: &Path,
    language: Language,
    required: u64,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::other(language.text("Invalid destination folder", "Ungültiger Zielordner"))
    })?;
    let name =
        Path::new(path.file_name().ok_or_else(|| {
            io::Error::other(language.text("Filename missing", "Dateiname fehlt"))
        })?);
    let destination = Folder::read(parent)?;
    let checked_source;
    let source = if let Some(source) = source {
        source
    } else {
        checked_source = crate::source_io::with_permit(false, || {
            let mut folder = Folder::read(source_path)?;
            folder.fixed_source = is_fixed(&folder).unwrap_or(false);
            Ok::<_, io::Error>(folder)
        })?;
        &checked_source
    };
    if source.contains(&destination) || destination.path.starts_with(&source.path) {
        return Err(io::Error::other(language.text(
            "Choose a folder outside the source.",
            "Wähle einen Ordner außerhalb der Quelle.",
        )));
    }
    if source.identity.0 == destination.identity.0 && !source.fixed_source {
        return Err(io::Error::other(language.text(
            "Choose a different drive from the source card.",
            "Wähle ein anderes Laufwerk als die Quellkarte.",
        )));
    }
    let parent = Destination::open(&destination)?.parent(Path::new(""), false)?;
    if parent.occupied(name)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            language.text(
                "The destination file already exists.",
                "Die Zieldatei existiert bereits.",
            ),
        ));
    }
    check_capacity(parent.available_bytes()?, required)?;
    let temporary = temporary_name()?;
    let temporary = Path::new(&temporary);
    let mut output = parent.create(temporary)?;
    let owner = Stamp::read(&output)?;
    if let Err(error) = write(&mut output).and_then(|()| output.sync_all()) {
        if let Err(cleanup) = parent.remove_incomplete(temporary, output, &owner) {
            return Err(io::Error::new(
                error.kind(),
                format!("{error}. Could not reclaim the incomplete export: {cleanup}"),
            ));
        }
        return Err(error);
    }
    let written = Stamp::read(&output)?;
    #[cfg(windows)]
    let _identity_handle = {
        let pin = parent.pin_identity(temporary)?;
        if !written.same_identity(&Stamp::read(&pin)?) {
            return Err(io::Error::other(
                "The staged export changed before publication",
            ));
        }
        drop(output);
        pin
    };

    let staged = parent.read(temporary)?;
    if !written.same_identity(&Stamp::read(&staged)?) || staged.metadata()?.len() != required {
        return Err(io::Error::other(
            "The staged export changed before publication",
        ));
    }

    if let Err(error) = parent.publish(temporary, name) {
        let _ = parent.remove_owned(temporary, &owner);
        return Err(error);
    }
    parent.sync()?;
    let published = parent.read(name)?;
    if !written.same_identity(&Stamp::read(&published)?) || published.metadata()?.len() != required
    {
        return Err(io::Error::other(
            "The published export does not match the staged file",
        ));
    }
    Ok(())
}

pub(super) fn temporary_name() -> io::Result<String> {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce)
        .map_err(|_| io::Error::other("Could not generate a temporary file name"))?;
    Ok(format!(
        ".imagesort-{:032x}.part",
        u128::from_le_bytes(nonce)
    ))
}

fn component(path: &Path) -> io::Result<&OsStr> {
    let mut parts = path.components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(name)), None) if path.as_os_str() == name => Ok(name),
        _ => Err(io::Error::other("Invalid destination path component")),
    }
}

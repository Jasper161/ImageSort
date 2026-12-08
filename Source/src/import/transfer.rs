use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::destination::{Destination, Parent, check_capacity, temporary_name};
use super::model::{Job, Member, Stage, Stamp, State};
use crate::source::{Root, validate};
use crate::source_io::{SourceAccess, with_permit};

const CHUNK: usize = 512 * 1024;
const SPACE_RECHECK_BYTES: u64 = 64 * 1024 * 1024;
pub const UNDO_FOLDER: &str = "ImageSort-Undo";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Point {
    TemporaryCreated,
    ChunkWritten,
    FileSynced,
    StageRecorded,
    Renamed,
    PublicationRecorded,
}

pub trait Hooks {
    fn checkpoint(&mut self, point: Point) -> io::Result<()>;

    fn available_bytes(&mut self, parent: &Parent) -> io::Result<u64> {
        parent.available_bytes()
    }

    fn write(&mut self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }
}

impl<H: FnMut(Point) -> io::Result<()>> Hooks for H {
    fn checkpoint(&mut self, point: Point) -> io::Result<()> {
        self(point)
    }
}

pub struct Failure {
    pub error: io::Error,
    pub waiting: bool,
}

impl Failure {
    pub fn disk_full(&self) -> bool {
        !self.waiting
            && (self.error.kind() == io::ErrorKind::StorageFull
                || disk_full_code(self.error.raw_os_error()))
    }
}

#[cfg(windows)]
fn disk_full_code(code: Option<i32>) -> bool {
    matches!(code, Some(39 | 112 | 1295 | 1816))
}
#[cfg(target_os = "linux")]
fn disk_full_code(code: Option<i32>) -> bool {
    matches!(code, Some(28 | 122))
}

#[cfg(target_os = "macos")]
fn disk_full_code(code: Option<i32>) -> bool {
    matches!(code, Some(libc::ENOSPC | libc::EDQUOT))
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            waiting: false,
        }
    }
}

fn source_error(error: io::Error) -> Failure {
    #[cfg(windows)]
    let disconnected = matches!(error.raw_os_error(), Some(3 | 15 | 21 | 55 | 1117 | 1167));
    #[cfg(target_os = "linux")]
    let disconnected = matches!(error.raw_os_error(), Some(5 | 6 | 19 | 116 | 123));
    #[cfg(target_os = "macos")]
    let disconnected = matches!(
        error.raw_os_error(),
        Some(libc::EIO | libc::ENXIO | libc::ENODEV | libc::ESTALE)
    );
    Failure {
        waiting: disconnected
            || matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotConnected
            ),
        error,
    }
}

#[cfg(test)]
pub fn run(
    job: &mut Job,
    save: impl FnMut(&Job) -> io::Result<()>,
    progress: impl FnMut(usize, u64),
    hooks: impl Hooks,
) -> Result<(), Failure> {
    run_with_access(job, save, progress, hooks, &SourceAccess::default())
}

pub fn run_with_access(
    job: &mut Job,
    mut save: impl FnMut(&Job) -> io::Result<()>,
    progress: impl FnMut(usize, u64),
    mut hooks: impl Hooks,
    access: &SourceAccess,
) -> Result<(), Failure> {
    let mut buffer = vec![0; CHUNK];
    prepare_staging(job, &mut buffer, &mut save)?;
    stage_members(job, &mut buffer, &mut save, progress, &mut hooks, access)?;

    for index in 0..job.members.len() {
        if !job.members[index].published {
            publish_member(job, index, &mut save, &mut hooks)?;
        }
    }
    job.state = State::Imported;
    save(job)?;
    Ok(())
}

struct UndoMove<'a> {
    parent: Parent,
    name: &'a Path,
    // On Windows the verification handle permits renames while denying writes.
    _file: File,
    owner: Stamp,
    len: u64,
    modified: std::time::SystemTime,
}

pub fn undo(job: &Job) -> io::Result<()> {
    let Some(first) = job.members.iter().find_map(|member| member.stage.as_ref()) else {
        return Ok(());
    };
    // The random staging name is durable and distinct for each import of this photo.
    let recovery_path = Path::new(UNDO_FOLDER).join(
        first
            .temporary
            .trim_start_matches(".imagesort-")
            .trim_end_matches(".part"),
    );
    let destination = Destination::open(&job.destination)?;
    let recovery = match destination.parent(&recovery_path, false) {
        Ok(parent) => Some(parent),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut moves = Vec::new();
    let mut buffer = vec![0; CHUNK];
    for member in job.members.iter().filter(|member| member.stage.is_some()) {
        if let Some(item) = undo_member(&destination, recovery.as_ref(), member, &mut buffer)? {
            moves.push(item);
        }
    }
    // Validate all members before moving either file of a pair.
    if !moves.is_empty() {
        let recovery = match recovery {
            Some(parent) => parent,
            None => destination.parent(&recovery_path, true)?,
        };
        for item in moves {
            item.move_to(&recovery)?;
        }
    }
    for member in job.members.iter().filter(|member| member.stage.is_some()) {
        cleanup(&job.destination, member)?;
    }
    Ok(())
}

fn undo_member<'a>(
    destination: &Destination,
    recovery: Option<&Parent>,
    member: &'a Member,
    buffer: &mut [u8],
) -> io::Result<Option<UndoMove<'a>>> {
    let stage = stage(member);
    let parent = destination.parent(parent_of(stage), false)?;
    check_parent(parent.identity()?, stage)?;
    let name = Path::new(member.source.name());
    // An unrecorded publication is possible only after the temporary was staged
    // and the rename removed it. Leave unrelated files at unclaimed names alone.
    let possibly_published = member.published
        || (stage.digest.is_some() && !parent.occupied(Path::new(&stage.temporary))?);
    if !possibly_published {
        return Ok(None);
    }
    let recovered = match recovery {
        Some(recovery) if recovery.occupied(name)? => Some(recovery),
        _ => None,
    };
    let file = match recovered.unwrap_or(&parent).read(name) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound && recovered.is_none() => {
            parent.sync()?;
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let modified = file.metadata()?.modified()?;
    let owner = Stamp::read(&file)?;
    let same_owner = stage.owner.as_ref().is_some_and(|recorded| {
        recorded.can_remove()
            && (recorded == &owner
                || (!member.published && recovered_owner(&file, recorded, &owner)))
    });
    if !same_owner {
        return Err(io::Error::other(format!(
            "Destination file identity changed: {}",
            stage.output.display()
        )));
    }
    verify_with_owner(&file, member, &owner, buffer)
        .map_err(|error| io::Error::other(format!("{}: {error}", stage.output.display())))?;
    if let Some(recovered) = recovered {
        match parent.read(name) {
            Ok(published) if Stamp::read(&published)? == owner => {
                return Err(io::Error::other(format!(
                    "The file is still present in both locations: {}",
                    stage.output.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        recovered.sync()?;
        parent.sync()?;
        return Ok(None);
    }
    Ok(Some(UndoMove {
        parent,
        name,
        _file: file,
        owner,
        len: member.source.len,
        modified,
    }))
}

impl UndoMove<'_> {
    fn move_to(self, recovery: &Parent) -> io::Result<()> {
        let current = self.parent.read(self.name)?;
        check_owner(&current, self.len, &self.owner)?;
        if current.metadata()?.modified()? != self.modified {
            return Err(io::Error::other("Destination file changed before undo"));
        }
        self.parent.move_to(self.name, recovery, self.name)?;
        let still_same = recovery.read(self.name).and_then(|file| {
            check_owner(&file, self.len, &self.owner)?;
            Ok(file.metadata()?.modified()? == self.modified)
        });
        if !matches!(still_same, Ok(true)) {
            // A concurrent change must never be overwritten. If restoration is
            // blocked, keep both entries and report where the moved item is.
            if let Err(error) = recovery.move_to(self.name, &self.parent, self.name) {
                return Err(io::Error::other(format!(
                    "{}: could not restore the changed file from {UNDO_FOLDER}: {error}",
                    self.name.display(),
                )));
            }
            recovery.sync()?;
            self.parent.sync()?;
            return Err(io::Error::other(format!(
                "{}: destination file changed during undo",
                self.name.display()
            )));
        }
        recovery.sync()?;
        self.parent.sync()
    }
}

fn prepare_staging(
    job: &mut Job,
    buffer: &mut [u8],
    save: &mut impl FnMut(&Job) -> io::Result<()>,
) -> io::Result<()> {
    if job.members[0].stage.is_some() {
        if !reconcile(job, buffer, save)? {
            return Ok(());
        }
        for member in &job.members {
            cleanup(&job.destination, member)?;
        }
    }
    plan(job)?;
    save(job)
}

fn stage_members(
    job: &mut Job,
    buffer: &mut [u8],
    save: &mut impl FnMut(&Job) -> io::Result<()>,
    mut progress: impl FnMut(usize, u64),
    hooks: &mut impl Hooks,
    access: &SourceAccess,
) -> Result<(), Failure> {
    // Staged and published members can finish without the original card.
    let mut lease = None;
    let mut root = None;
    let mut remaining = job
        .members
        .iter()
        .filter(|member| !member.published && stage(member).digest.is_none())
        .try_fold(0u64, |sum, member| sum.checked_add(member.source.len))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Import exceeds the destination size limit",
            )
        })?;
    for index in 0..job.members.len() {
        let member = &job.members[index];
        if member.published || stage(member).digest.is_some() {
            continue;
        }
        if root.is_none() {
            lease = Some(access.lease().map_err(source_error)?);
            root = Some(
                source_read(access, || job.source.check()).map_err(|error| Failure {
                    error,
                    waiting: true,
                })?,
            );
        }
        let len = member.source.len;
        stage_member(
            root.as_ref().expect("source checked"),
            job,
            index,
            buffer,
            save,
            |bytes| progress(index, bytes),
            hooks,
            access,
            remaining,
        )?;
        remaining -= len;
    }

    drop(root);
    drop(lease);
    Ok(())
}

fn publish_member(
    job: &mut Job,
    index: usize,
    save: &mut impl FnMut(&Job) -> io::Result<()>,
    hooks: &mut impl Hooks,
) -> io::Result<()> {
    let member = &job.members[index];
    let stage = stage(member);
    let destination = Destination::open(&job.destination)?;
    let parent = destination.parent(parent_of(stage), false)?;
    check_parent(parent.identity()?, stage)?;
    let temporary = Path::new(&stage.temporary);
    let output = Path::new(member.source.name());
    let file = parent.read(temporary)?;
    check_file(&file, member)?;
    parent.publish(temporary, output)?;
    hooks.checkpoint(Point::Renamed)?;
    parent.sync()?;
    let published = parent.read(output)?;
    let stamp = Stamp::read(&published)?;
    if !stamp.same_identity(&Stamp::read(&file)?)
        || published.metadata()?.len() != member.source.len
    {
        return Err(io::Error::other(
            "Published file identity or byte count changed",
        ));
    }
    stage_mut(job, index).owner = Some(stamp);
    job.members[index].published = true;
    save(job)?;
    hooks.checkpoint(Point::PublicationRecorded)
}

fn stage_member(
    root: &Root,
    job: &mut Job,
    index: usize,
    buffer: &mut [u8],
    save: &mut impl FnMut(&Job) -> io::Result<()>,
    mut progress: impl FnMut(u64),
    hooks: &mut impl Hooks,
    access: &SourceAccess,
    remaining: u64,
) -> Result<(), Failure> {
    let source = job.members[index].source.clone();
    let mut input = source_read(access, || {
        let file = root.open_file(&source.relative)?;
        validate(&file, &source)?;
        Ok(file)
    })
    .map_err(source_error)?;
    let destination = Destination::open(&job.destination)?;
    let plan = stage(&job.members[index]);
    let parent = destination.parent(parent_of(plan), false)?;
    check_parent(parent.identity()?, plan)?;
    check_capacity(hooks.available_bytes(&parent)?, remaining)?;
    let temporary = plan.temporary.clone();
    let mut output = parent.create(Path::new(&temporary))?;
    hooks.checkpoint(Point::TemporaryCreated)?;
    let owner = Stamp::read(&output)?;
    stage_mut(job, index).owner = Some(owner.clone());
    let result = (|| -> Result<(), Failure> {
        save(job)?;
        let mut digest = blake3::Hasher::new();
        let mut bytes = 0;
        let mut next_check = SPACE_RECHECK_BYTES;
        loop {
            let count = source_read(access, || input.read(buffer)).map_err(source_error)?;
            if count == 0 {
                break;
            }
            if bytes >= next_check {
                check_capacity(hooks.available_bytes(&parent)?, remaining - bytes)?;
                next_check = bytes.saturating_add(SPACE_RECHECK_BYTES);
            }
            bytes += count as u64;
            if bytes > source.len {
                return Err(io::Error::other("Source grew during copying").into());
            }
            hooks.write(&mut output, &buffer[..count])?;
            digest.update(&buffer[..count]);
            progress(bytes);
            hooks.checkpoint(Point::ChunkWritten)?;
        }
        source_read(access, || validate(&input, &source)).map_err(source_error)?;
        drop(input);
        if bytes != source.len {
            return Err(io::Error::other("Source size changed while copying").into());
        }
        output.sync_all()?;
        parent.sync()?;
        hooks.checkpoint(Point::FileSynced)?;
        stage_mut(job, index).digest = Some(*digest.finalize().as_bytes());
        save(job)?;
        hooks.checkpoint(Point::StageRecorded)?;
        Ok(())
    })();
    if let Err(mut failure) = result {
        if (failure.disk_full() || failure.error.kind() == io::ErrorKind::FileTooLarge)
            && stage(&job.members[index]).digest.is_none()
            && let Err(error) = parent.remove_incomplete(Path::new(&temporary), output, &owner)
        {
            failure.error = io::Error::new(
                failure.error.kind(),
                format!(
                    "{}. Could not reclaim the incomplete stage: {error}",
                    failure.error
                ),
            );
        }
        return Err(failure);
    }
    Ok(())
}

fn source_read<T>(access: &SourceAccess, read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    with_permit(false, || {
        access.check()?;
        read().inspect_err(|_| access.report_fault())
    })
}

fn reconcile(
    job: &mut Job,
    buffer: &mut [u8],
    save: &mut impl FnMut(&Job) -> io::Result<()>,
) -> io::Result<bool> {
    let destination = Destination::open(&job.destination)?;
    let mut conflict = false;
    for index in 0..job.members.len() {
        let member = &job.members[index];
        let stage = stage(member);
        let parent = destination.parent(parent_of(stage), false)?;
        check_parent(parent.identity()?, stage)?;
        let temporary = Path::new(&stage.temporary);
        let output = Path::new(member.source.name());
        let has_temporary = parent.occupied(temporary)?;
        if parent.occupied(output)? {
            if member.published {
                verify(parent.read(output)?, member, buffer)?;
            } else if !has_temporary && stage.digest.is_some() {
                // A rename may have completed before its state reached SQLite.
                // A digest mismatch on the recorded identity is a conflict, not a fresh collision.
                let file = parent.read(output)?;
                let stamp = Stamp::read(&file)?;
                if stage
                    .owner
                    .as_ref()
                    .is_some_and(|owner| recovered_owner(&file, owner, &stamp))
                {
                    verify_with_owner(&file, member, &stamp, buffer)?;
                    parent.sync()?;
                    stage_mut(job, index).owner = Some(stamp);
                    job.members[index].published = true;
                    save(job)?;
                } else {
                    return Err(io::Error::other(format!(
                        "Publication ownership is uncertain at {}. Restore the expected file before retrying.",
                        stage.output.display()
                    )));
                }
            } else {
                conflict = true;
            }
        } else if member.published {
            return Err(io::Error::other(format!(
                "Published file is missing at {}",
                stage.output.display()
            )));
        } else if has_temporary
            && stage.digest.is_some()
            && parent
                .read(temporary)
                .and_then(|file| verify(file, member, buffer))
                .is_ok()
        {
            // The staged member is intact.
        } else {
            cleanup(&job.destination, member)?;
            let stage = stage_mut(job, index);
            stage.temporary = temporary_name()?;
            stage.owner = None;
            stage.digest = None;
            save(job)?;
        }
    }
    if conflict && job.members.iter().any(|member| member.published) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "An output is occupied. Move the conflicting file elsewhere, then retry. Published members were kept.",
        ));
    }
    Ok(conflict)
}

fn cleanup(destination: &super::model::Folder, member: &Member) -> io::Result<()> {
    let stage = stage(member);
    let Some(owner) = &stage.owner else {
        return Ok(());
    };
    if !owner.can_remove() {
        return Ok(());
    }
    let destination = Destination::open(destination)?;
    let parent = destination.parent(parent_of(stage), false)?;
    check_parent(parent.identity()?, stage)?;
    let name = Path::new(&stage.temporary);
    if parent.occupied(name)?
        && parent
            .read(name)
            .and_then(|file| Stamp::read(&file))
            .is_ok_and(|stamp| stamp == *owner)
    {
        parent.remove_owned(name, owner)?;
    }
    Ok(())
}

fn plan(job: &mut Job) -> io::Result<()> {
    let destination = Destination::open(&job.destination)?;
    let folder = job.members[0]
        .source
        .relative
        .parent()
        .and_then(Path::file_name)
        .unwrap_or_else(|| job.source.path.file_name().unwrap_or_default());
    let prefix: String = folder
        .to_string_lossy()
        .chars()
        .take(36)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    for index in 0..10_000 {
        let mut plan = Vec::new();
        for member in &job.members {
            let mut relative = PathBuf::from(member.type_dir());
            if index == 1 {
                relative.push(format!("{prefix}_{}", &job.id[..16]));
            } else if index > 1 {
                relative.push(format!("{prefix}_{}_{index}", &job.id[..16]));
            }
            let parent = destination.parent(&relative, true)?;
            if parent.occupied(Path::new(member.source.name()))? {
                break;
            }
            plan.push(Stage {
                output: relative.join(member.source.name()),
                temporary: temporary_name()?,
                parent: parent.identity()?,
                owner: None,
                digest: None,
            });
        }
        if plan.len() == job.members.len() {
            for (member, stage) in job.members.iter_mut().zip(plan) {
                member.stage = Some(stage);
            }
            return Ok(());
        }
    }
    Err(io::Error::other(
        "Could not allocate an unused output folder",
    ))
}

fn check_parent(identity: crate::source::FileIdentity, stage: &Stage) -> io::Result<()> {
    if identity != stage.parent {
        return Err(io::Error::other(
            "The planned destination directory was replaced",
        ));
    }
    Ok(())
}

fn check_file(file: &File, member: &Member) -> io::Result<()> {
    let owner = stage(member)
        .owner
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing temporary file owner"))?;
    check_owner(file, member.source.len, owner)
}

fn check_owner(file: &File, len: u64, owner: &Stamp) -> io::Result<()> {
    if !owner.reliable() || &Stamp::read(file)? != owner || file.metadata()?.len() != len {
        return Err(io::Error::other(
            "Destination file identity or byte count changed",
        ));
    }
    Ok(())
}

fn recovered_owner(_file: &File, recorded: &Stamp, observed: &Stamp) -> bool {
    #[cfg(windows)]
    {
        // NTFS tunneling can assign an old creation timestamp when a name is reused.
        super::destination::is_ntfs(_file) && recorded.same_identity(observed)
    }
    #[cfg(unix)]
    {
        recorded.can_remove() && recorded == observed
    }
}

fn verify(file: File, member: &Member, buffer: &mut [u8]) -> io::Result<()> {
    let owner = stage(member)
        .owner
        .as_ref()
        .ok_or_else(|| io::Error::other("Missing temporary file owner"))?;
    verify_with_owner(&file, member, owner, buffer)
}

fn verify_with_owner(
    mut file: &File,
    member: &Member,
    owner: &Stamp,
    buffer: &mut [u8],
) -> io::Result<()> {
    check_owner(file, member.source.len, owner)?;
    let mut digest = blake3::Hasher::new();
    let mut bytes = 0;
    loop {
        let count = file.read(buffer)?;
        if count == 0 {
            break;
        }
        bytes += count as u64;
        if bytes > member.source.len {
            break;
        }
        digest.update(&buffer[..count]);
    }
    check_owner(file, member.source.len, owner)?;
    if bytes != member.source.len || stage(member).digest != Some(*digest.finalize().as_bytes()) {
        return Err(io::Error::other(
            "Destination digest does not match the journal",
        ));
    }
    Ok(())
}

fn stage(member: &Member) -> &Stage {
    member.stage.as_ref().expect("planned member")
}

fn stage_mut(job: &mut Job, index: usize) -> &mut Stage {
    job.members[index].stage.as_mut().expect("planned member")
}

fn parent_of(stage: &Stage) -> &Path {
    stage.output.parent().expect("planned output has a parent")
}

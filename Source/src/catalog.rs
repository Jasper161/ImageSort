use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::SystemTime;

use crate::source::FileIdentity;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Jpeg,
    Raw,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhotoMode {
    #[default]
    Hybrid,
    RawOnly,
    JpegOnly,
}

impl PhotoMode {
    pub fn for_source(records: &[Pairing]) -> Self {
        if !records.is_empty()
            && records
                .iter()
                .all(|record| record.has_kind(Kind::Raw) && !record.has_kind(Kind::Jpeg))
        {
            Self::RawOnly
        } else {
            Self::Hybrid
        }
    }

    pub fn file_filter(self) -> Option<Kind> {
        match self {
            Self::RawOnly => Some(Kind::Raw),
            Self::JpegOnly => Some(Kind::Jpeg),
            Self::Hybrid => None,
        }
    }
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Raw => "RAW",
        }
    }

    pub fn from_extension(extension: &OsStr) -> Option<Self> {
        let extension = extension.as_encoded_bytes().to_ascii_lowercase();
        match extension.as_slice() {
            b"jpg" | b"jpeg" => Some(Self::Jpeg),
            b"arw" | b"cr2" | b"cr3" | b"nef" | b"nrw" | b"raf" | b"dng" | b"orf" | b"rw2"
            | b"pef" | b"srw" => Some(Self::Raw),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct SourceFile {
    #[serde(with = "crate::import::native_path")]
    pub relative: PathBuf,
    pub kind: Kind,
    pub len: u64,
    #[serde(with = "crate::import::system_time")]
    pub modified: SystemTime,
    pub identity: FileIdentity,
}

impl SourceFile {
    pub fn name(&self) -> &OsStr {
        self.relative
            .file_name()
            .expect("source file has a basename")
    }

    pub fn review_key(&self) -> String {
        let parent = self.relative.parent().expect("relative file");
        let stem = self
            .relative
            .file_stem()
            .expect("recognized file has a stem");
        let mut hash = blake3::Hasher::new();
        crate::import::native_path::hash(&mut hash, parent.as_os_str());
        crate::import::native_path::hash(&mut hash, &stem.to_ascii_lowercase());
        hash.finalize().to_hex().to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pairing {
    Pair {
        jpeg: SourceFile,
        raw: SourceFile,
    },
    JpegOnly(SourceFile),
    RawOnly(SourceFile),
    Ambiguous {
        jpegs: Vec<SourceFile>,
        raws: Vec<SourceFile>,
    },
}

impl Pairing {
    pub fn files_of_kind(&self, kind: Kind) -> &[SourceFile] {
        match (self, kind) {
            (Self::Pair { jpeg, .. } | Self::JpegOnly(jpeg), Kind::Jpeg) => {
                std::slice::from_ref(jpeg)
            }
            (Self::Pair { raw, .. } | Self::RawOnly(raw), Kind::Raw) => std::slice::from_ref(raw),
            (Self::Ambiguous { jpegs, .. }, Kind::Jpeg) => jpegs,
            (Self::Ambiguous { raws, .. }, Kind::Raw) => raws,
            _ => &[],
        }
    }

    pub fn has_kind(&self, kind: Kind) -> bool {
        !self.files_of_kind(kind).is_empty()
    }

    pub fn files(&self) -> impl Iterator<Item = &SourceFile> {
        self.files_of_kind(Kind::Jpeg)
            .iter()
            .chain(self.files_of_kind(Kind::Raw))
    }

    pub fn review_key(&self) -> String {
        self.files().next().expect("nonempty group").review_key()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PhotoId(pub usize);

pub fn pair_directory(files: Vec<SourceFile>) -> Vec<Pairing> {
    let mut groups = BTreeMap::<_, (Vec<_>, Vec<_>)>::new();
    for file in files {
        let stem = file
            .relative
            .file_stem()
            .expect("recognized file has a stem");
        let (jpegs, raws) = groups
            .entry(stem.as_encoded_bytes().to_ascii_lowercase())
            .or_default();
        match file.kind {
            Kind::Jpeg => jpegs.push(file),
            Kind::Raw => raws.push(file),
        }
    }

    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by(|(left, _), (right, _)| natural_cmp(left, right));
    groups
        .into_iter()
        .map(
            |(_, (mut jpegs, mut raws))| match (jpegs.len(), raws.len()) {
                (1, 1) => Pairing::Pair {
                    jpeg: jpegs.remove(0),
                    raw: raws.remove(0),
                },
                (1, 0) => Pairing::JpegOnly(jpegs.remove(0)),
                (0, 1) => Pairing::RawOnly(raws.remove(0)),
                _ => {
                    jpegs.sort_by(|a, b| natural_name(a.name(), b.name()));
                    raws.sort_by(|a, b| natural_name(a.name(), b.name()));
                    Pairing::Ambiguous { jpegs, raws }
                }
            },
        )
        .collect()
}

pub fn natural_name(left: &OsStr, right: &OsStr) -> Ordering {
    let (left, right) = (left.as_encoded_bytes(), right.as_encoded_bytes());
    natural_cmp(left, right).then_with(|| left.cmp(right))
}

fn natural_cmp(mut left: &[u8], mut right: &[u8]) -> Ordering {
    while let (Some(&a), Some(&b)) = (left.first(), right.first()) {
        let order = if a.is_ascii_digit() && b.is_ascii_digit() {
            let a_len = left.iter().take_while(|c| c.is_ascii_digit()).count();
            let b_len = right.iter().take_while(|c| c.is_ascii_digit()).count();
            let a = significant_digits(&left[..a_len]);
            let b = significant_digits(&right[..b_len]);
            left = &left[a_len..];
            right = &right[b_len..];
            a.len()
                .cmp(&b.len())
                .then_with(|| a.cmp(b))
                .then(a_len.cmp(&b_len))
        } else {
            left = &left[1..];
            right = &right[1..];
            a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len())
}

fn significant_digits(digits: &[u8]) -> &[u8] {
    &digits[digits
        .iter()
        .position(|&digit| digit != b'0')
        .unwrap_or(digits.len())..]
}

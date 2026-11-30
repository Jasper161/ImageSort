use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::Folder;
use crate::catalog::{Pairing, SourceFile};

#[derive(Clone)]
pub struct Review {
    pub folder: Folder,
    pub records: Vec<Pairing>,
    pub cursor: Option<String>,
    pub viewed: HashSet<String>,
    pub skipped: HashSet<String>,
    pub skip_history: Vec<String>,
    pub choices: HashMap<String, Vec<SourceFile>>,
    pub accepted: HashMap<String, String>,
    pub complete: bool,
    pub layout: ReviewLayout,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewLayout {
    pub open_only: bool,
    pub reverse_order: bool,
    pub metadata_open: bool,
    pub filmstrip_open: bool,
    pub grid: bool,
}

impl Default for ReviewLayout {
    fn default() -> Self {
        Self {
            open_only: false,
            reverse_order: false,
            metadata_open: true,
            filmstrip_open: true,
            grid: false,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct PhotoReview {
    pub skipped: bool,
    pub choice: Option<Vec<SourceFile>>,
    #[serde(default)]
    pub accepted: Option<String>,
}

#[derive(Clone)]
pub enum Decision {
    Skip,
    Unskip,
    Choose(Vec<SourceFile>),
}

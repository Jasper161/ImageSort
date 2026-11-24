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
    pub choices: HashMap<String, Vec<SourceFile>>,
    pub accepted: HashMap<String, String>,
    pub complete: bool,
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
    Choose(Vec<SourceFile>),
}

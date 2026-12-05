use eframe::egui;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub browse_only: bool,
    pub start_on_home: bool,
    pub remember_window_size: bool,
    pub preview_cache: PreviewCacheLimit,
}

impl Preferences {
    pub fn apply_navigation(self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("browse-only"), self.browse_only));
    }

    pub fn browse_only(ctx: &egui::Context) -> bool {
        ctx.data(|data| {
            data.get_temp(egui::Id::new("browse-only"))
                .unwrap_or_default()
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewCacheLimit {
    #[serde(rename = "512_mib")]
    MiB512,
    #[serde(rename = "1_gib")]
    GiB1,
    #[default]
    #[serde(rename = "2_gib")]
    GiB2,
    #[serde(rename = "4_gib")]
    GiB4,
    #[serde(rename = "8_gib")]
    GiB8,
}

impl PreviewCacheLimit {
    pub const ALL: [Self; 5] = [Self::MiB512, Self::GiB1, Self::GiB2, Self::GiB4, Self::GiB8];

    pub const fn bytes(self) -> u64 {
        match self {
            Self::MiB512 => 512 << 20,
            Self::GiB1 => 1 << 30,
            Self::GiB2 => 2 << 30,
            Self::GiB4 => 4 << 30,
            Self::GiB8 => 8 << 30,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MiB512 => "512 MiB",
            Self::GiB1 => "1 GiB",
            Self::GiB2 => "2 GiB",
            Self::GiB4 => "4 GiB",
            Self::GiB8 => "8 GiB",
        }
    }
}

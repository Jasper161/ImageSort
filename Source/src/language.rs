use eframe::egui;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Language {
    English,
    #[default]
    German,
}

impl Language {
    pub fn code(self) -> &'static str {
        self.text("en", "de")
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "en" => Some(Self::English),
            "de" => Some(Self::German),
            _ => None,
        }
    }

    pub fn text<'a>(self, english: &'a str, german: &'a str) -> &'a str {
        match self {
            Self::English => english,
            Self::German => german,
        }
    }

    pub fn current(ctx: &egui::Context) -> Self {
        ctx.data(|data| {
            data.get_temp(egui::Id::new("ui-language"))
                .unwrap_or_default()
        })
    }

    pub fn apply(self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("ui-language"), self));
        ctx.request_repaint();
    }
}

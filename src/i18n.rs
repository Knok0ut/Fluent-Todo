use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Language {
    #[default]
    Chinese,
    English,
}

impl Language {
    pub const fn pick<'a>(self, chinese: &'a str, english: &'a str) -> &'a str {
        match self {
            Self::Chinese => chinese,
            Self::English => english,
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Chinese => Self::English,
            Self::English => Self::Chinese,
        }
    }

    pub const fn switch_label(self) -> &'static str {
        match self {
            Self::Chinese => "EN",
            Self::English => "中文",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Language;

    #[test]
    fn language_switches_and_selects_text() {
        assert_eq!(Language::Chinese.pick("中文", "English"), "中文");
        assert_eq!(Language::English.pick("中文", "English"), "English");
        assert_eq!(Language::Chinese.toggled(), Language::English);
        assert_eq!(Language::English.switch_label(), "中文");
    }
}

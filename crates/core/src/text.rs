//! Visible texts in Spanish, Catalan and English.
//!
//! Each text carries the three languages together: if one is missing, it doesn't compile.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Es,
    Ca,
    En,
}

impl Lang {
    /// System language, for the first launch: Spanish or Catalan if the system
    /// uses one of them; otherwise, English.
    pub fn from_locale(locale: &str) -> Self {
        let code = locale.to_ascii_lowercase();
        if code.starts_with("ca") {
            Lang::Ca
        } else if code.starts_with("es") {
            Lang::Es
        } else {
            Lang::En
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub es: &'static str,
    pub ca: &'static str,
    pub en: &'static str,
}

impl Text {
    pub const fn new(es: &'static str, ca: &'static str, en: &'static str) -> Self {
        Self { es, ca, en }
    }

    /// Text that is the same in every language (proper names, acronyms…).
    pub const fn same(text: &'static str) -> Self {
        Self {
            es: text,
            ca: text,
            en: text,
        }
    }

    pub const fn get(self, lang: Lang) -> &'static str {
        match lang {
            Lang::Es => self.es,
            Lang::Ca => self.ca,
            Lang::En => self.en,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Lang;

    #[test]
    fn locale() {
        assert_eq!(Lang::from_locale("ca-ES"), Lang::Ca);
        assert_eq!(Lang::from_locale("es-ES"), Lang::Es);
        assert_eq!(Lang::from_locale("es_MX.UTF-8"), Lang::Es);
        assert_eq!(Lang::from_locale("en-US"), Lang::En);
        assert_eq!(Lang::from_locale("de-DE"), Lang::En);
    }
}

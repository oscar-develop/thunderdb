//! The visual key filter: the name (starts with, contains, ends with or is), the type and the
//! expiry, for those who don't write Redis patterns. The pattern stays one click away, with the
//! name's pattern already in it.

use eframe::egui::{Key, Label, Response, RichText, Role, TextEdit, Ui, WidgetInfo};
use thunderdb_redis::filter::{Expiry, KeyFilter, Kind, NameOp, Narrowing};

use crate::i18n::{self, tr};
use crate::widgets::choice::Choice;
use crate::widgets::confirm::Confirm;

fn op_label(op: NameOp) -> &'static str {
    match op {
        NameOp::StartsWith => tr(i18n::OP_STARTS),
        NameOp::Contains => tr(i18n::OP_CONTAINS),
        NameOp::EndsWith => tr(i18n::OP_ENDS),
        NameOp::Equals => tr(i18n::OP_EQUALS),
    }
}

/// The expiry as it is chosen; the amount is typed apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExpiryChoice {
    #[default]
    Any,
    Never,
    Expires,
    Within,
    Beyond,
}

impl ExpiryChoice {
    const ALL: [ExpiryChoice; 5] = [
        ExpiryChoice::Any,
        ExpiryChoice::Never,
        ExpiryChoice::Expires,
        ExpiryChoice::Within,
        ExpiryChoice::Beyond,
    ];

    fn label(self) -> &'static str {
        match self {
            ExpiryChoice::Any => tr(i18n::ANY_VALUE),
            ExpiryChoice::Never => tr(i18n::EXPIRY_NEVER),
            ExpiryChoice::Expires => tr(i18n::EXPIRY_SOME),
            ExpiryChoice::Within => tr(i18n::EXPIRY_WITHIN),
            ExpiryChoice::Beyond => tr(i18n::EXPIRY_BEYOND),
        }
    }

    fn takes_amount(self) -> bool {
        matches!(self, ExpiryChoice::Within | ExpiryChoice::Beyond)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    Seconds,
    Minutes,
    #[default]
    Hours,
    Days,
}

impl Unit {
    const ALL: [Unit; 4] = [Unit::Seconds, Unit::Minutes, Unit::Hours, Unit::Days];

    fn seconds(self) -> u64 {
        match self {
            Unit::Seconds => 1,
            Unit::Minutes => 60,
            Unit::Hours => 3_600,
            Unit::Days => 86_400,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Unit::Seconds => tr(i18n::UNIT_SECONDS),
            Unit::Minutes => tr(i18n::UNIT_MINUTES),
            Unit::Hours => tr(i18n::UNIT_HOURS),
            Unit::Days => tr(i18n::UNIT_DAYS),
        }
    }
}

/// What the bar asks of the explorer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Search,
    ToPattern,
    ToVisual,
}

pub struct KeyFilterBar {
    /// The name, and the type. The expiry is `expiry`, `amount` and `unit`.
    pub filter: KeyFilter,
    /// The name is chosen with an operator; otherwise, the pattern is written.
    pub visual: bool,
    pub expiry: ExpiryChoice,
    pub amount: String,
    pub unit: Unit,
    pub leave: Option<Confirm>,
}

impl Default for KeyFilterBar {
    fn default() -> Self {
        Self {
            filter: KeyFilter::default(),
            visual: true,
            expiry: ExpiryChoice::Any,
            amount: String::new(),
            unit: Unit::default(),
            leave: None,
        }
    }
}

impl KeyFilterBar {
    /// The expiry asked for. `None` while the amount isn't a number: then it isn't applied.
    pub fn expiry(&self) -> Option<Expiry> {
        let amount = || -> Option<u64> {
            let n: f64 = self.amount.trim().replace(',', ".").parse().ok()?;
            (n.is_finite() && n >= 0.0).then(|| (n * self.unit.seconds() as f64).round() as u64)
        };
        Some(match self.expiry {
            ExpiryChoice::Any => Expiry::Any,
            ExpiryChoice::Never => Expiry::Never,
            ExpiryChoice::Expires => Expiry::Expires,
            ExpiryChoice::Within => Expiry::Within(amount()?),
            ExpiryChoice::Beyond => Expiry::Beyond(amount()?),
        })
    }

    /// The type and expiry the keys are searched with.
    pub fn narrowing(&self) -> Narrowing {
        Narrowing {
            kind: self.filter.kind,
            expiry: self.expiry().unwrap_or_default(),
        }
    }

    /// `Nombre [operator] [text]`. `true` if Enter was pressed in the text.
    pub fn name(&mut self, ui: &mut Ui) -> bool {
        ui.label(tr(i18n::KEY_NAME));
        pick(
            ui,
            "redis-name-op",
            120.0,
            &mut self.filter.name_op,
            &NameOp::ALL,
            op_label,
        );
        let field = ui
            .add(
                TextEdit::singleline(&mut self.filter.name)
                    .hint_text(tr(i18n::KEY_NAME_HINT))
                    .desired_width(190.0),
            )
            .on_hover_text(tr(i18n::KEY_NAME_HELP));
        field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, tr(i18n::KEY_NAME)));
        field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
    }

    /// `Tipo [..]  Caducidad [..] [amount] [unit]`. `Search` if a choice changed, or Enter was
    /// pressed in the amount.
    pub fn narrowing_ui(&mut self, ui: &mut Ui) -> Option<Action> {
        let before = (self.filter.kind, self.expiry, self.unit);
        ui.label(tr(i18n::KEY_TYPE));
        let kinds: Vec<Option<Kind>> = std::iter::once(None)
            .chain(Kind::ALL.into_iter().map(Some))
            .collect();
        let kind_label = |kind: Option<Kind>| kind.map_or(tr(i18n::ANY_VALUE), Kind::name);
        pick(
            ui,
            "redis-key-type",
            118.0,
            &mut self.filter.kind,
            &kinds,
            kind_label,
        )
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, tr(i18n::KEY_TYPE)));
        ui.label(tr(i18n::KEY_EXPIRY))
            .on_hover_text(tr(i18n::KEY_EXPIRY_HELP));
        let expiry_label = |choice: ExpiryChoice| choice.label();
        pick(
            ui,
            "redis-key-expiry",
            140.0,
            &mut self.expiry,
            &ExpiryChoice::ALL,
            expiry_label,
        )
        .on_hover_text(tr(i18n::KEY_EXPIRY_HELP))
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, tr(i18n::KEY_EXPIRY)));
        // A choice that needs an amount starts with one, so it searches at once.
        if self.expiry != before.1 && self.expiry.takes_amount() && self.amount.trim().is_empty() {
            self.amount = "24".into();
        }
        let mut enter = false;
        if self.expiry.takes_amount() {
            let field = ui.add(
                TextEdit::singleline(&mut self.amount)
                    .hint_text("10")
                    .desired_width(44.0),
            );
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, tr(i18n::VALUE_HINT)));
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            pick(
                ui,
                "redis-key-unit",
                80.0,
                &mut self.unit,
                &Unit::ALL,
                |unit| unit.label(),
            );
            if self.expiry().is_none() {
                ui.add(Label::new(
                    RichText::new(tr(i18n::INCOMPLETE)).small().weak(),
                ));
            }
        }
        let changed = before != (self.filter.kind, self.expiry, self.unit);
        // An expiry waiting for its amount isn't searched yet.
        let ready = !self.expiry.takes_amount() || self.expiry().is_some();
        ((changed && ready) || enter).then_some(Action::Search)
    }

    /// The link to switch between the name and the pattern.
    pub fn switch_link(&self, ui: &mut Ui) -> Option<Action> {
        if self.visual {
            ui.link(tr(i18n::WRITE_PATTERN))
                .on_hover_text(tr(i18n::WRITE_PATTERN_HELP))
                .clicked()
                .then_some(Action::ToPattern)
        } else {
            ui.link(tr(i18n::VISUAL_FILTER))
                .clicked()
                .then_some(Action::ToVisual)
        }
    }

    /// Back to the name from a pattern. `false` if the pattern can't be written with the name:
    /// then nothing changes.
    pub fn take_pattern(&mut self, pattern: &str) -> bool {
        match self.filter.with_pattern(pattern) {
            Some(filter) => {
                self.filter = filter;
                self.visual = true;
                true
            }
            None => false,
        }
    }
}

/// A searchable list of fixed choices; `value` changes when one is picked.
fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    salt: &str,
    width: f32,
    value: &mut T,
    all: &[T],
    label: impl Fn(T) -> &'static str,
) -> Response {
    let labels: Vec<&str> = all.iter().map(|v| label(*v)).collect();
    let current = all.iter().position(|v| v == value);
    let (response, picked) = Choice::new(salt, label(*value))
        .width(width)
        .show(ui, &labels, current);
    if let Some(i) = picked {
        *value = all[i];
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_amounts() {
        let mut bar = KeyFilterBar::default();
        assert_eq!(bar.expiry(), Some(Expiry::Any));
        bar.expiry = ExpiryChoice::Within;
        assert_eq!(bar.expiry(), None);
        assert_eq!(bar.narrowing().expiry, Expiry::Any);
        bar.amount = "10".into();
        assert_eq!(bar.expiry(), Some(Expiry::Within(36_000)));
        bar.amount = "1,5".into();
        assert_eq!(bar.expiry(), Some(Expiry::Within(5_400)));
        bar.expiry = ExpiryChoice::Beyond;
        bar.unit = Unit::Days;
        bar.amount = " 2 ".into();
        assert_eq!(bar.expiry(), Some(Expiry::Beyond(172_800)));
        bar.amount = "-1".into();
        assert_eq!(bar.expiry(), None);
    }

    #[test]
    fn patterns_go_back_to_the_name_when_they_can() {
        let mut bar = KeyFilterBar {
            visual: false,
            ..KeyFilterBar::default()
        };
        assert!(bar.take_pattern("user:*"));
        assert!(bar.visual);
        assert_eq!(
            (bar.filter.name_op, bar.filter.name.as_str()),
            (NameOp::StartsWith, "user:")
        );
        bar.visual = false;
        assert!(!bar.take_pattern("user:?"));
        assert!(!bar.visual);
        assert_eq!(bar.filter.name, "user:");
    }
}

//! Validate a retention change without touching saved settings or history.

use gpui_kit::{App, Context, Window};
use ropy_core::config::settings::StorageSettings;
use rust_i18n::t;

use super::RopyBoard;
use crate::gui::settings::GlobalSettings;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::gui) enum LimitEdit {
    Unchanged,
    Invalid { min: usize, max: usize },
    Changed { value: usize, lowers_limit: bool },
}

impl LimitEdit {
    pub(in crate::gui) const fn shows_feedback(&self) -> bool {
        matches!(
            self,
            Self::Invalid { .. }
                | Self::Changed {
                    lowers_limit: true,
                    ..
                }
        )
    }

    fn validate(input: &str, current: usize) -> Self {
        let input = input.trim();
        if input.is_empty() {
            return Self::Unchanged;
        }
        let range = StorageSettings::STORAGE_RANGE;
        match input.parse::<usize>() {
            Ok(value) if value == current => Self::Unchanged,
            Ok(value) if range.contains(&value) => Self::Changed {
                value,
                lowers_limit: value < current,
            },
            _ => Self::Invalid {
                min: *range.start(),
                max: *range.end(),
            },
        }
    }
}

impl RopyBoard {
    pub(in crate::gui) fn storage_edit(&self, cx: &App) -> LimitEdit {
        let value = self
            .settings_editor
            .settings_max_storage_input
            .read(cx)
            .value();
        GlobalSettings::read(cx, |s| {
            LimitEdit::validate(&value, s.storage.max_storage_records)
        })
    }

    pub(in crate::gui) fn save_storage_limit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let LimitEdit::Changed { value, .. } = self.storage_edit(cx) else {
            return;
        };
        if let Err(message) = Self::persist_settings_update(cx, |settings| {
            settings.storage.max_storage_records = value;
        }) {
            Self::notify_settings_save_failed(window, cx, &message);
            return;
        }

        self.settings_editor
            .settings_max_storage_input
            .update(cx, |input, cx| {
                input.set_placeholder(value.to_string(), window, cx);
                input.set_value("", window, cx);
            });
        self.refresh_history(cx, true);
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::LimitEdit::{self, Changed, Invalid, Unchanged};

    #[test]
    fn test_storage_limit_only_saves_a_different_number_in_range() {
        for input in ["", "   ", "0200"] {
            assert_eq!(LimitEdit::validate(input, 200), Unchanged);
        }
        for input in ["abc", "0", "100001"] {
            assert_eq!(
                LimitEdit::validate(input, 200),
                Invalid {
                    min: 1,
                    max: 100_000
                }
            );
        }
        assert_eq!(
            LimitEdit::validate(" 1 ", 200),
            Changed {
                value: 1,
                lowers_limit: true,
            }
        );
        assert!(LimitEdit::validate(" 1 ", 200).shows_feedback());
        assert_eq!(
            LimitEdit::validate("100000", 200),
            Changed {
                value: 100_000,
                lowers_limit: false,
            }
        );
        assert!(!LimitEdit::validate("100000", 200).shows_feedback());
        assert!(!LimitEdit::validate("200", 200).shows_feedback());
        assert!(LimitEdit::validate("0", 200).shows_feedback());
    }
}

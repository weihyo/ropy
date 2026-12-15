//! Each limit saves independently. Validate it against the other *saved* limit.

use gpui_kit::{App, Context, Entity, Window, component::input::InputState};
use ropy_core::config::settings::StorageSettings;
use rust_i18n::t;

use super::RopyBoard;
use crate::gui::settings::GlobalSettings;

#[derive(Clone, Copy)]
#[expect(clippy::redundant_pub_crate)]
pub(crate) enum StorageLimit {
    History,
    Storage,
}

#[derive(Debug, PartialEq, Eq)]
#[expect(clippy::redundant_pub_crate)]
pub(crate) enum LimitEdit {
    Unchanged,
    Invalid { min: usize, max: usize },
    Changed(usize),
}

impl StorageLimit {
    pub(crate) const fn input(self, board: &RopyBoard) -> &Entity<InputState> {
        match self {
            Self::History => &board.settings_editor.settings_max_history_input,
            Self::Storage => &board.settings_editor.settings_max_storage_input,
        }
    }

    pub(crate) fn edit(self, board: &RopyBoard, cx: &App) -> LimitEdit {
        let value = self.input(board).read(cx).value();
        GlobalSettings::read(cx, |s| self.validate(&value, &s.storage))
    }

    fn validate(self, input: &str, settings: &StorageSettings) -> LimitEdit {
        let input = input.trim();
        if input.is_empty() {
            return LimitEdit::Unchanged;
        }
        let history = settings.max_history_records;
        let storage = settings.max_storage_records;
        let (current, min, max) = match self {
            Self::History => (
                history,
                *StorageSettings::HISTORY_RANGE.start(),
                storage.min(*StorageSettings::HISTORY_RANGE.end()),
            ),
            Self::Storage => (
                storage,
                history.max(*StorageSettings::STORAGE_RANGE.start()),
                *StorageSettings::STORAGE_RANGE.end(),
            ),
        };
        match input.parse::<usize>() {
            Ok(value) if value == current => LimitEdit::Unchanged,
            Ok(value) if (min..=max).contains(&value) => LimitEdit::Changed(value),
            _ => LimitEdit::Invalid { min, max },
        }
    }
}

impl RopyBoard {
    pub(crate) fn save_storage_limit(
        &mut self,
        limit: StorageLimit,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let LimitEdit::Changed(value) = limit.edit(self, cx) else {
            return;
        };
        if let Err(message) = Self::persist_settings_update(cx, |settings| match limit {
            StorageLimit::History => settings.storage.max_history_records = value,
            StorageLimit::Storage => settings.storage.max_storage_records = value,
        }) {
            Self::notify_settings_save_failed(window, cx, &message);
            return;
        }

        limit.input(self).update(cx, |input, cx| {
            input.set_placeholder(value.to_string(), window, cx);
            input.set_value("", window, cx);
        });
        match limit {
            StorageLimit::History => self.refresh_records_from_repository(cx),
            StorageLimit::Storage => self.refresh_history(cx, true),
        }
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LimitEdit::{Changed, Invalid, Unchanged},
        StorageLimit::{History, Storage},
        StorageSettings,
    };

    #[test]
    fn test_storage_limit_only_saves_a_different_number_in_range() {
        let mut settings = StorageSettings::default();
        settings.max_history_records = 100;
        settings.max_storage_records = 20_000;
        for input in ["", "   ", "0100"] {
            assert_eq!(History.validate(input, &settings), Unchanged);
        }
        for input in ["abc", "0", "10001"] {
            assert_eq!(
                History.validate(input, &settings),
                Invalid {
                    min: 1,
                    max: 10_000
                }
            );
        }
        assert_eq!(History.validate(" 1 ", &settings), Changed(1));
        assert_eq!(History.validate("10000", &settings), Changed(10_000));
        assert_eq!(Storage.validate("100000", &settings), Changed(100_000));
        assert_eq!(
            Storage.validate("100001", &settings),
            Invalid {
                min: 100,
                max: 100_000
            }
        );
    }

    #[test]
    fn test_storage_limits_may_meet_but_not_cross() {
        let mut settings = StorageSettings::default();
        settings.max_history_records = 10;
        settings.max_storage_records = 20;
        assert_eq!(History.validate("20", &settings), Changed(20));
        assert_eq!(
            History.validate("21", &settings),
            Invalid { min: 1, max: 20 }
        );
        assert_eq!(Storage.validate("10", &settings), Changed(10));
        assert_eq!(
            Storage.validate("9", &settings),
            Invalid {
                min: 10,
                max: 100_000
            }
        );
    }
}

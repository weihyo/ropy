//! Update-check settings handlers (`auto_check`, `include_prerelease`).

use gpui_kit::{Context, Window};
use rust_i18n::t;

use super::RopyBoard;
use crate::{
    gui::settings::GlobalSettings,
    updater::{errors::UpdateFailure, models::UpdateStatus},
};

impl RopyBoard {
    pub(crate) fn save_auto_check_enabled(
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_value = GlobalSettings::read(cx, |s| s.update.auto_check);
        if enabled == previous_value {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.update.auto_check = enabled;
        }) {
            Self::notify_settings_save_failed(window, cx, &error_message);
            return;
        }

        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }

    pub(crate) fn save_include_prerelease_enabled(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let previous_value = GlobalSettings::read(cx, |s| s.update.include_prerelease);
        if enabled == previous_value {
            return;
        }

        if let Err(error_message) = Self::persist_settings_update(cx, |settings| {
            settings.update.include_prerelease = enabled;
        }) {
            Self::notify_settings_save_failed(window, cx, &error_message);
            return;
        }

        let reset_prerelease_error = !enabled
            && matches!(
                self.update_manager.status,
                UpdateStatus::Error(failure) if failure != UpdateFailure::Restart
            )
            && self.update_manager.release.as_ref().is_some_and(|release| {
                semver::Version::parse(&release.version)
                    .is_ok_and(|version| !version.pre.is_empty())
            });
        if reset_prerelease_error
            || matches!(
                self.update_manager.status,
                UpdateStatus::Available(_) | UpdateStatus::UpToDate
            )
        {
            self.update_manager.status = UpdateStatus::Idle;
            self.update_manager.release = None;
        }
        Self::notify_settings_success(window, cx, t!("settings_save_success"));
        cx.notify();
    }
}

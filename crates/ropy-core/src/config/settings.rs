use std::{
    cfg_select,
    collections::{BTreeMap, BTreeSet},
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{language_id::Language, theme_id::ThemeId};

const LIMITS_VERSION: u8 = 2;
const DEFAULT_MAX_STORAGE_RECORDS: usize = 200;
/// 40% is the lowest opacity that still keeps text legible during testing;
/// going lower made the UI effectively unusable.
const MIN_WINDOW_OPACITY_PERCENT: u8 = 40;
const MAX_WINDOW_OPACITY_PERCENT: u8 = 100;

/// Failure to load or safely persist application settings.
#[derive(Debug, Error)]
pub enum SettingsError {
    /// Saving is blocked until a previously invalid configuration has been repaired.
    #[error("settings recovery required; repair config.toml and restart before saving")]
    RecoveryRequired,
    /// The platform has no usable configuration directory.
    #[error("config directory not found")]
    ConfigDirectoryNotFound,
    /// A configuration file operation failed.
    #[error("failed to access settings file at {path:?}: {source}")]
    Io {
        /// Configuration path associated with the failed operation.
        path: PathBuf,
        /// Underlying filesystem error.
        #[source]
        source: std::io::Error,
    },
    /// The configuration is not valid TOML or contains incompatible value types.
    #[error("failed to parse settings file: {0}")]
    Deserialize(#[from] toml::de::Error),
    /// The settings cannot be represented as TOML.
    #[error("failed to serialize settings: {0}")]
    Serialize(#[from] toml::ser::Error),
}

/// Persisted preferences plus a non-serialized guard against overwriting invalid files.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
#[non_exhaustive]
pub struct Settings {
    /// Shortcut preferences; native key syntax is validated by the desktop adapter.
    pub hotkey: HotkeySettings,
    /// Application shortcut overrides; key syntax and action names are validated by the GUI.
    pub keybindings: KeybindingSettings,
    /// Formats to save from new clipboard changes.
    pub capture: CaptureSettings,
    /// Ordinary history retention.
    pub storage: StorageSettings,
    /// Bundled theme used when system appearance following is disabled.
    pub theme: ThemeId,
    /// Independent light/dark theme choices and system appearance following.
    pub appearance: AppearanceSettings,
    /// Window opacity preferences.
    pub window: WindowSettings,
    /// History presentation mode.
    pub layout: LayoutSettings,
    /// Requested operating-system login behavior.
    pub autostart: AutoStartSettings,
    /// Selected locale code.
    pub language: Language,
    /// Release-check preferences.
    pub update: UpdateSettings,
    /// Preview activation preferences.
    pub preview: PreviewSettings,
    /// Behavior when a history entry is confirmed.
    pub confirm: ConfirmSettings,
    /// Multi-selection of text entries in history.
    pub multi_selection: MultiSelectionSettings,
    /// Runtime protection after a failed load; never persisted in config.toml.
    #[serde(skip)]
    recovery_required: bool,
}

/// User overrides for history commands. Omitted actions inherit their default keys;
/// an empty key list disables an action's history shortcuts.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct KeybindingSettings {
    /// Stable action identifiers mapped to replacement key lists.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub history: BTreeMap<String, Vec<String>>,
}

impl Settings {
    /// Return defaults that cannot be saved over an unreadable user configuration.
    #[must_use]
    pub fn recovery_defaults() -> Self {
        Self {
            // Never re-enable excluded formats when the user's choices are unreadable.
            capture: CaptureSettings {
                formats: BTreeSet::new(),
            },
            recovery_required: true,
            ..Self::default()
        }
    }

    /// Whether a failed configuration load prevents saving this value.
    #[must_use]
    pub const fn is_recovery_required(&self) -> bool {
        self.recovery_required
    }

    /// Resolve the application configuration directory for the current user.
    ///
    /// # Errors
    /// Returns `ConfigDirectoryNotFound` when the platform cannot resolve a user directory.
    pub fn config_dir() -> Result<PathBuf, SettingsError> {
        dirs::config_dir()
            .map(|dir| dir.join("ropy"))
            .ok_or(SettingsError::ConfigDirectoryNotFound)
    }

    /// Resolve the current user's `config.toml` path.
    ///
    /// # Errors
    /// Returns `ConfigDirectoryNotFound` when the platform cannot resolve a user directory.
    pub fn config_file() -> Result<PathBuf, SettingsError> {
        Ok(Self::config_dir()?.join("config.toml"))
    }

    /// Load settings with Serde defaults for omitted fields so partial
    /// files keep working across upgrades,
    /// and clamping storage limits and opacity to their supported ranges.
    /// The application must validate native shortcut syntax before registration.
    ///
    /// # Errors
    /// Returns an error if the configuration cannot be read or parsed.
    pub fn load() -> Result<Self, SettingsError> {
        let config_dir = Self::config_dir()?;
        Self::load_from_dir(&config_dir)
    }

    /// Load and validate `config.toml` from an explicit directory, using defaults if absent.
    /// Native shortcut syntax must be validated by the application before registration.
    ///
    /// # Errors
    /// Returns an error if the directory cannot be created or the file cannot be read or parsed.
    pub fn load_from_dir(config_dir: &Path) -> Result<Self, SettingsError> {
        let config_file = config_dir.join("config.toml");

        std::fs::create_dir_all(config_dir).map_err(|source| SettingsError::Io {
            path: config_dir.to_path_buf(),
            source,
        })?;

        let config_content = match std::fs::read_to_string(&config_file) {
            Ok(content) => content,
            // A dangling symlink is an unreadable configuration, not a first launch.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && config_file
                        .symlink_metadata()
                        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(Self::default().validated());
            }
            Err(source) => {
                return Err(SettingsError::Io {
                    path: config_file,
                    source,
                });
            }
        };

        Self::from_config_content(&config_content)
    }

    fn from_config_content(config_content: &str) -> Result<Self, SettingsError> {
        let settings: Self = toml::from_str(config_content)?;
        Ok(settings.validated())
    }

    /// Atomically persist settings to the current user's configuration file.
    ///
    /// # Errors
    /// Returns an error during recovery protection, serialization or atomic file persistence.
    pub fn save(&self) -> Result<(), SettingsError> {
        let config_file = Self::config_file()?;
        self.save_to_file(&config_file)
    }

    /// Atomically persist settings to an explicit path, preserving the old file on failure.
    ///
    /// # Errors
    /// Returns an error during recovery protection, serialization or atomic file persistence.
    pub fn save_to_file(&self, config_file: &Path) -> Result<(), SettingsError> {
        if self.is_recovery_required() {
            return Err(SettingsError::RecoveryRequired);
        }
        let toml_string = toml::to_string_pretty(self)?;
        if config_file.parent().is_none() {
            return Err(SettingsError::ConfigDirectoryNotFound);
        }
        crate::atomic_write::write_atomic(config_file, |file| {
            file.write_all(toml_string.as_bytes())
        })
        .map_err(|source| SettingsError::Io {
            path: config_file.to_path_buf(),
            source,
        })
    }

    fn validated(mut self) -> Self {
        self.validate_window_opacity();
        self.validate_storage();
        self
    }

    fn validate_window_opacity(&mut self) {
        self.window.normalize_opacity();
    }

    fn validate_storage(&mut self) {
        self.storage.max_storage_records = self.storage.max_storage_records.clamp(
            *StorageSettings::STORAGE_RANGE.start(),
            *StorageSettings::STORAGE_RANGE.end(),
        );
    }
}

/// Action to perform after confirming a history entry.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmMode {
    /// Write the entry to the clipboard without synthesizing a paste action.
    #[default]
    CopyToClipboard,
    /// Wait for the clipboard write before pasting into the previous application.
    PasteImmediately,
}

/// Persisted history layout preference.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayoutMode {
    /// Show history as a list.
    #[default]
    List,
    /// Show history as a grid.
    Grid,
}

impl LayoutMode {
    /// Return supported layouts in selector order.
    #[must_use]
    pub const fn all() -> [Self; 2] {
        [Self::List, Self::Grid]
    }
}

/// Preferences for the history layout.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
#[non_exhaustive]
pub struct LayoutSettings {
    /// Selected behavior for this preference group.
    pub mode: LayoutMode,
}

/// Preferences for confirming a history entry.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
#[non_exhaustive]
pub struct ConfirmSettings {
    /// Selected behavior for this preference group.
    pub mode: ConfirmMode,
}

/// Preferences for selecting multiple text entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct MultiSelectionSettings {
    /// Allow selecting text entries together in list and grid views.
    pub enabled: bool,
}

impl Default for MultiSelectionSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Theme choices used when following the operating system's appearance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct AppearanceSettings {
    /// Follow the operating system's light/dark appearance; opt-in for old configurations.
    pub follow_system: bool,
    /// Bundled theme used for light appearance.
    pub light_theme: ThemeId,
    /// Bundled theme used for dark appearance.
    pub dark_theme: ThemeId,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            follow_system: false,
            light_theme: ThemeId::default(),
            dark_theme: ThemeId::new("ropy-dark"),
        }
    }
}

/// Persisted window appearance preferences.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct WindowSettings {
    /// Allowed range is [`WindowSettings::MIN_OPACITY_PERCENT`] through
    /// [`WindowSettings::MAX_OPACITY_PERCENT`];
    /// values outside that band are clamped at load time.
    pub opacity_percent: u8,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            opacity_percent: MAX_WINDOW_OPACITY_PERCENT,
        }
    }
}

impl WindowSettings {
    /// Lowest supported opacity, in percent.
    pub const MIN_OPACITY_PERCENT: u8 = MIN_WINDOW_OPACITY_PERCENT;
    /// Fully opaque window value, in percent.
    pub const MAX_OPACITY_PERCENT: u8 = MAX_WINDOW_OPACITY_PERCENT;

    /// Clamp opacity to the supported range.
    pub fn normalize_opacity(&mut self) {
        self.opacity_percent = self
            .opacity_percent
            .clamp(MIN_WINDOW_OPACITY_PERCENT, MAX_WINDOW_OPACITY_PERCENT);
    }
}

/// Serialized shortcut preferences; registration belongs to the desktop adapter.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct HotkeySettings {
    /// `+`-separated chord parsed by `global_hotkey` (e.g. `cmd+shift+v`).
    /// The desktop adapter validates native key syntax before registration.
    pub activation_key: String,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        Self {
            activation_key: cfg_select! {
                target_os = "macos" => "control+shift+d".to_string(),
                _ => "ctrl+shift+d".to_string(),
            },
        }
    }
}

/// Representations that Ropy can save from a clipboard change.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum CaptureFormat {
    /// Plain text without formatting.
    Text,
    /// Plain text accompanied by HTML or RTF.
    RichText,
    /// An image and its thumbnail.
    Image,
    /// A list of local file paths.
    Files,
}

impl CaptureFormat {
    /// Supported formats in settings display order.
    #[must_use]
    pub const fn all() -> [Self; 4] {
        [Self::Text, Self::RichText, Self::Image, Self::Files]
    }
}

/// Formats enabled for new history entries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct CaptureSettings {
    /// Omit to enable all formats. An empty set pauses capture.
    pub formats: BTreeSet<CaptureFormat>,
}

impl Default for CaptureSettings {
    fn default() -> Self {
        Self {
            formats: CaptureFormat::all().into(),
        }
    }
}

/// Retention policy for ordinary (neither pinned nor favorite) records.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "StoredLimits", into = "StoredLimits")]
#[non_exhaustive]
pub struct StorageSettings {
    /// Number of ordinary records to keep after cleanup.
    pub max_storage_records: usize,
}

// Only the persistence boundary knows about the former display limit. Without
// a version, a missing display field still meant a minimum retention of 100.
#[derive(Serialize, Deserialize)]
struct StoredLimits {
    limits_version: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_history_records: Option<usize>,
    max_storage_records: Option<usize>,
}

impl TryFrom<StoredLimits> for StorageSettings {
    type Error = &'static str;

    fn try_from(stored: StoredLimits) -> Result<Self, Self::Error> {
        let storage = stored
            .max_storage_records
            .unwrap_or(DEFAULT_MAX_STORAGE_RECORDS);
        let max_storage_records = match stored.limits_version {
            None => storage.max(stored.max_history_records.unwrap_or(100).clamp(1, 10_000)),
            Some(LIMITS_VERSION) => storage,
            Some(_) => return Err("unsupported storage.limits_version"),
        };
        Ok(Self {
            max_storage_records,
        })
    }
}

impl From<StorageSettings> for StoredLimits {
    fn from(settings: StorageSettings) -> Self {
        Self {
            limits_version: Some(LIMITS_VERSION),
            max_history_records: None,
            max_storage_records: Some(settings.max_storage_records),
        }
    }
}

impl StorageSettings {
    /// Supported retained-storage limits.
    pub const STORAGE_RANGE: std::ops::RangeInclusive<usize> = 1..=100_000;
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            max_storage_records: DEFAULT_MAX_STORAGE_RECORDS,
        }
    }
}

/// Requested login-startup preference.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
#[non_exhaustive]
pub struct AutoStartSettings {
    /// Whether the application should start when the user logs in.
    pub enabled: bool,
}

/// Automatic update discovery preferences.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct UpdateSettings {
    /// Whether periodic release checks are enabled.
    pub auto_check: bool,
    /// Whether pre-release versions may be offered.
    pub include_prerelease: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto_check: true,
            include_prerelease: false,
        }
    }
}

/// Activation preferences for record previews.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct PreviewSettings {
    /// Whether hovering a record opens its preview.
    pub hover_preview_enabled: bool,
    /// Whether the Space key opens a preview.
    pub space_preview_enabled: bool,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            hover_preview_enabled: true,
            space_preview_enabled: true,
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "Settings fixtures must parse and serialize before comparing persisted values"
)]
mod tests {
    use std::assert_matches;

    use rstest::rstest;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn test_settings_keybindings_save_preserves_overrides_without_materializing_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, "[keybindings.history]\ndelete_record = [\"delete\", \"ctrl-d\"]\ntoggle_favorite = []\n").unwrap();
        let mut settings = Settings::load_from_dir(directory.path()).unwrap();
        assert_eq!(
            settings.keybindings.history["delete_record"],
            ["delete", "ctrl-d"]
        );
        assert_eq!(
            settings.keybindings.history["toggle_favorite"],
            Vec::<String>::new()
        );
        assert!(!settings.keybindings.history.contains_key("select_next"));
        settings.storage.max_storage_records = 75;
        settings.save_to_file(&path).unwrap();
        let loaded = Settings::load_from_dir(directory.path()).unwrap();
        assert_eq!(loaded.keybindings, settings.keybindings);
        assert_eq!(loaded.storage.max_storage_records, 75);

        std::fs::write(&path, "[keybindings.history]\n").unwrap();
        assert_eq!(
            Settings::load_from_dir(directory.path())
                .unwrap()
                .keybindings
                .history,
            BTreeMap::new()
        );
    }

    #[rstest]
    #[case("[keybindings.histroy]\ndelete_record = []")]
    #[case("[keybindings.history]\ndelete_record = \"delete\"")]
    #[case("[keybindings.history]\ndelete_record = [1]")]
    fn test_settings_invalid_keybinding_structure_preserves_file(#[case] content: &str) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, content).unwrap();
        assert!(Settings::load_from_dir(directory.path()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
    }

    #[rstest]
    #[case("ropy-light")]
    #[case("everforest-night")]
    fn test_settings_legacy_theme_keeps_fixed_appearance(#[case] code: &str) {
        let settings = Settings::from_config_content(&format!("theme = {code:?}")).unwrap();

        assert_eq!(settings.theme.code(), code);
        assert!(!settings.appearance.follow_system);
        assert_eq!(settings.appearance.light_theme.code(), "ropy-light");
        assert_eq!(settings.appearance.dark_theme.code(), "ropy-dark");
    }

    #[test]
    fn test_settings_appearance_save_load_preserves_independent_choices() {
        let directory = tempfile::tempdir().unwrap();
        let mut settings = Settings {
            theme: ThemeId::new("ropy-dark"),
            ..Settings::default()
        };
        settings.appearance.follow_system = true;
        settings.appearance.light_theme = ThemeId::new("nord-light");
        settings.appearance.dark_theme = ThemeId::new("everforest-night");
        settings
            .save_to_file(&directory.path().join("config.toml"))
            .unwrap();

        let loaded = Settings::load_from_dir(directory.path()).unwrap();
        assert_eq!(loaded.appearance, settings.appearance);
        assert_eq!(loaded.theme, settings.theme);
    }

    #[test]
    fn test_settings_partial_appearance_fills_missing_theme_defaults() {
        let settings = Settings::from_config_content(
            "[appearance]\nfollow_system = true\nlight_theme = \"nord-light\"",
        )
        .unwrap();

        assert!(settings.appearance.follow_system);
        assert_eq!(settings.appearance.light_theme.code(), "nord-light");
        assert_eq!(settings.appearance.dark_theme.code(), "ropy-dark");
    }

    #[rstest]
    #[case("[storage]\nmax_storage_records = 250", &[
        CaptureFormat::Text, CaptureFormat::RichText, CaptureFormat::Image, CaptureFormat::Files
    ])]
    #[case("[capture]\nformats = [\"text\"]", &[CaptureFormat::Text])]
    #[case("[capture]\nformats = []", &[])]
    fn test_settings_capture_formats_survive_save(
        #[case] config: &str,
        #[case] expected: &[CaptureFormat],
    ) {
        let settings = Settings::from_config_content(config).unwrap();
        assert_eq!(settings.capture.formats, expected.iter().copied().collect());
        let saved = toml::to_string(&settings).unwrap();
        let loaded = Settings::from_config_content(&saved).unwrap();
        assert_eq!(loaded.capture, settings.capture);
    }

    #[test]
    fn test_settings_recovery_after_invalid_load_blocks_save_and_preserves_file() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("config.toml");
        let original = "[storage\nmax_history_records = nope";
        std::fs::write(&path, original).expect("write config");
        assert!(Settings::load_from_dir(directory.path()).is_err());
        let mut settings = Settings::recovery_defaults();
        settings.storage.max_storage_records = 50;

        assert!(settings.save_to_file(&path).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).expect("read config"),
            original
        );
        assert!(settings.is_recovery_required());
        assert!(settings.capture.formats.is_empty());

        std::fs::write(&path, "[storage]\nmax_storage_records = 175").expect("repair config");
        let loaded = Settings::load_from_dir(directory.path()).expect("reload config");
        assert!(!loaded.is_recovery_required());
        assert_eq!(loaded.storage.max_storage_records, 175);
        loaded.save_to_file(&path).expect("save after recovery");
    }

    #[test]
    fn test_settings_recovery_defaults_do_not_serialize_runtime_state() {
        let settings = Settings::recovery_defaults();
        assert!(settings.is_recovery_required());
        let content = toml::to_string(&settings).expect("serialize");
        assert!(!content.contains("recovery_required"));
    }

    #[test]
    fn test_default_settings() {
        let settings = Settings::default();
        assert_eq!(
            settings.storage.max_storage_records,
            DEFAULT_MAX_STORAGE_RECORDS
        );
        assert_eq!(settings.confirm.mode, ConfirmMode::CopyToClipboard);
        assert_eq!(settings.window.opacity_percent, 100);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_default_hotkey_settings_on_macos() {
        assert_eq!(HotkeySettings::default().activation_key, "control+shift+d");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn test_default_hotkey_settings_on_non_macos() {
        assert_eq!(HotkeySettings::default().activation_key, "ctrl+shift+d");
    }

    #[test]
    fn test_load_from_dir_when_config_missing_returns_defaults_without_host_state() {
        let temp_dir = TempDir::new().expect("Failed to create temp dir");

        let settings = Settings::load_from_dir(temp_dir.path()).expect("Failed to load settings");

        assert_eq!(
            settings.storage.max_storage_records,
            DEFAULT_MAX_STORAGE_RECORDS
        );
        assert!(!temp_dir.path().join("config.toml").exists());
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::looped("config.toml")]
    #[case::dangling("unavailable.toml")]
    fn test_load_from_dir_when_config_lookup_fails_requires_recovery(#[case] target: &str) {
        let temp_dir = TempDir::new().expect("Failed to create temp dir");
        let config_path = temp_dir.path().join("config.toml");
        std::os::unix::fs::symlink(target, &config_path).expect("Failed to create fixture");

        let result = Settings::load_from_dir(temp_dir.path());

        assert_matches!(result, Err(SettingsError::Io { path, .. }) if path == config_path);
        assert_matches!(
            Settings::recovery_defaults().save_to_file(&config_path),
            Err(SettingsError::RecoveryRequired)
        );
        assert_eq!(
            std::fs::read_link(config_path).expect("Failed to inspect fixture"),
            PathBuf::from(target)
        );
    }

    #[test]
    fn test_load_from_dir_when_config_is_invalid_preserves_original_file() {
        let temp_dir = TempDir::new().expect("Failed to create temp dir");
        let config_path = temp_dir.path().join("config.toml");
        let invalid_content = "[storage\nmax_history_records = nope";
        std::fs::write(&config_path, invalid_content).expect("Failed to write fixture");

        let result = Settings::load_from_dir(temp_dir.path());

        assert_matches!(result, Err(SettingsError::Deserialize(_)));
        assert_eq!(
            std::fs::read_to_string(config_path).expect("Failed to read fixture"),
            invalid_content
        );
    }

    #[test]
    fn test_theme_id_default() {
        let theme = ThemeId::default();

        assert_eq!(theme.code(), "ropy-light");
    }

    #[test]
    fn test_confirm_mode_serialization() {
        let toml = toml::to_string(&ConfirmSettings {
            mode: ConfirmMode::PasteImmediately,
        })
        .unwrap();
        assert!(toml.contains("paste_immediately"));

        let parsed: ConfirmSettings = toml::from_str(&toml).unwrap();
        assert_eq!(parsed.mode, ConfirmMode::PasteImmediately);
    }

    // ── Round-trip Tests ──────────────────────────────────────────

    #[test]
    fn test_save_load_round_trip() {
        let temp_dir = TempDir::new().expect("Failed to create temp dir");
        let config_path = temp_dir.path().join("config.toml");

        // Create settings with non-default values
        let mut settings = Settings::default();
        settings.storage.max_storage_records = 500;
        settings.theme = ThemeId::new("ropy-dark");
        settings.autostart.enabled = true;
        settings.language = Language::new("zh-CN");
        settings.update.auto_check = false;
        settings.update.include_prerelease = true;
        settings.preview.hover_preview_enabled = false;
        settings.preview.space_preview_enabled = false;
        settings.confirm.mode = ConfirmMode::PasteImmediately;
        settings.layout.mode = LayoutMode::Grid;
        settings.window.opacity_percent = 72;

        settings
            .save_to_file(&config_path)
            .expect("Failed to save settings");
        let loaded = Settings::load_from_dir(temp_dir.path()).expect("Failed to load settings");

        // Verify all fields match
        assert_eq!(loaded.storage.max_storage_records, 500);
        assert_eq!(loaded.theme.code(), "ropy-dark");
        assert!(loaded.autostart.enabled);
        assert_eq!(loaded.language.code(), "zh-CN");
        assert!(!loaded.update.auto_check);
        assert!(loaded.update.include_prerelease);
        assert!(!loaded.preview.hover_preview_enabled);
        assert!(!loaded.preview.space_preview_enabled);
        assert_eq!(loaded.confirm.mode, ConfirmMode::PasteImmediately);
        assert_eq!(loaded.layout.mode, LayoutMode::Grid);
        assert_eq!(loaded.window.opacity_percent, 72);
    }

    #[test]
    fn test_save_load_preserves_hotkey() {
        let temp_dir = TempDir::new().expect("Failed to create temp dir");
        let config_path = temp_dir.path().join("config.toml");

        let mut settings = Settings::default();
        settings.hotkey.activation_key = "ctrl+shift+x".to_string();

        let toml = toml::to_string_pretty(&settings).expect("Failed to serialize");
        std::fs::write(&config_path, toml).expect("Failed to write config");

        let content = std::fs::read_to_string(&config_path).expect("Failed to read config");
        let loaded: Settings = toml::from_str(&content).expect("Failed to deserialize");

        assert_eq!(loaded.hotkey.activation_key, "ctrl+shift+x");
    }

    // ── Config File Edge Cases ────────────────────────────────────

    #[test]
    fn test_load_partial_config() {
        let settings = Settings::from_config_content(
            r"
[storage]
max_history_records = 50

[window]
opacity_percent = 72
",
        )
        .expect("Failed to load partial config");

        assert_eq!(
            settings.storage.max_storage_records,
            DEFAULT_MAX_STORAGE_RECORDS
        );
        assert_eq!(settings.window.opacity_percent, 72);
        assert_eq!(settings.confirm.mode, ConfirmMode::CopyToClipboard);
        assert!(settings.multi_selection.enabled);
        assert!(settings.update.auto_check);
        assert_ne!(settings.hotkey.activation_key, "");
        assert_eq!(settings.theme.code(), "ropy-light");
        assert_eq!(settings.language.code(), "en");
    }

    #[test]
    fn test_load_config_with_extra_fields() {
        let settings = Settings::from_config_content(
            r#"
unknown_root = "ignored"

[storage]
max_history_records = 100
max_storage_records = 1000
unknown_storage = "ignored"

[hotkey]
activation_key = "ctrl+shift+v"
"#,
        )
        .expect("Failed to load config with extra fields");

        assert_eq!(settings.storage.max_storage_records, 1000);
        assert_eq!(settings.hotkey.activation_key, "ctrl+shift+v");
    }

    #[test]
    fn test_load_malformed_config() {
        let malformed = r"
[storage
max_history_records = 100
";

        let result = Settings::from_config_content(malformed);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_errors_include_source_details() {
        let error = Settings::from_config_content("[storage").expect_err("expected parse error");
        let rendered = format!("{error}");
        let prefix = "failed to parse settings file: ";

        assert!(rendered.starts_with(prefix));
        assert!(rendered.len() > prefix.len());
    }

    #[test]
    fn test_io_errors_include_source_details() {
        let error = SettingsError::Io {
            path: PathBuf::from("/tmp/config.toml"),
            source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied"),
        };
        let rendered = format!("{error}");

        assert!(rendered.contains("failed to access settings file at"));
        assert!(rendered.contains("permission denied"));
    }

    #[test]
    fn test_load_empty_config() {
        let settings = Settings::from_config_content("").expect("Failed to load empty config");

        assert_eq!(
            settings.storage.max_storage_records,
            DEFAULT_MAX_STORAGE_RECORDS
        );
        assert_eq!(settings.confirm.mode, ConfirmMode::CopyToClipboard);
        assert_eq!(settings.theme.code(), "ropy-light");
    }

    // ── ConfirmMode Tests ─────────────────────────────────────────

    #[test]
    fn test_confirm_mode_default() {
        let default = ConfirmMode::default();
        assert_matches!(default, ConfirmMode::CopyToClipboard);
    }

    #[test]
    fn test_layout_mode_default() {
        assert_eq!(LayoutMode::default(), LayoutMode::List);
    }

    #[test]
    fn test_layout_mode_serialization_round_trip() {
        let mut settings = Settings::default();
        settings.layout.mode = LayoutMode::Grid;

        let toml = toml::to_string_pretty(&settings).unwrap();
        assert!(toml.contains("[layout]"));
        assert!(toml.contains("mode = \"grid\""));

        let loaded: Settings = toml::from_str(&toml).unwrap();
        assert_eq!(loaded.layout.mode, LayoutMode::Grid);
    }

    #[test]
    fn test_layout_settings_default() {
        let layout = LayoutSettings::default();
        assert_eq!(layout.mode, LayoutMode::List);
    }

    // ── StorageSettings Tests ─────────────────────────────────────

    #[test]
    fn test_storage_settings_default() {
        let storage = StorageSettings::default();
        assert_eq!(storage.max_storage_records, DEFAULT_MAX_STORAGE_RECORDS);
    }

    #[rstest]
    #[case("max_history_records=100\nmax_storage_records=200", 200)]
    #[case("max_history_records=50\nmax_storage_records=80", 80)]
    #[case("max_history_records=500\nmax_storage_records=100", 500)]
    #[case("max_storage_records=80", 100)]
    #[case("max_history_records=500", 500)]
    #[case("max_history_records=99999", 10000)]
    #[case("max_history_records=0\nmax_storage_records=0", 1)]
    #[case(
        "limits_version=2\nmax_storage_records=80\nmax_history_records=500",
        80
    )]
    fn test_storage_upgrade_preserves_effective_limit_until_normal_save(
        #[case] fields: &str,
        #[case] expected: usize,
    ) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        let original = format!("[storage]\n{fields}");
        std::fs::write(&path, &original).unwrap();
        let mut settings = Settings::load_from_dir(dir.path()).unwrap();
        assert_eq!(settings.storage.max_storage_records, expected);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        settings.save_to_file(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("max_history_records"));
        assert!(saved.contains("limits_version = 2"));
        assert_eq!(
            Settings::load_from_dir(dir.path())
                .unwrap()
                .storage
                .max_storage_records,
            expected
        );
        settings.storage.max_storage_records = 80;
        settings.save_to_file(&path).unwrap();
        assert_eq!(
            Settings::load_from_dir(dir.path())
                .unwrap()
                .storage
                .max_storage_records,
            80
        );
    }

    #[rstest]
    #[case("limits_version=3")]
    #[case("limits_version='2'")]
    #[case("max_history_records=false")]
    #[case("max_storage_records='80'")]
    fn test_storage_unknown_version_or_invalid_field_fails_load(#[case] fields: &str) {
        assert!(Settings::from_config_content(&format!("[storage]\n{fields}")).is_err());
    }
    #[test]
    fn test_validate_storage_clamps_storage_to_supported_range() {
        let mut settings = Settings::default();
        settings.storage.max_storage_records = 0;
        settings.validate_storage();
        assert_eq!(settings.storage.max_storage_records, 1);

        settings.storage.max_storage_records = 999_999;
        settings.validate_storage();
        assert_eq!(settings.storage.max_storage_records, 100_000);
    }

    // ── UpdateSettings Tests ──────────────────────────────────────

    #[test]
    fn test_update_settings_default() {
        let update = UpdateSettings::default();
        assert!(update.auto_check);
        assert!(!update.include_prerelease);
    }

    // ── PreviewSettings Tests ─────────────────────────────────────

    #[test]
    fn test_preview_settings_default() {
        let preview = PreviewSettings::default();
        assert!(preview.hover_preview_enabled);
        assert!(preview.space_preview_enabled);
    }

    #[test]
    fn test_window_settings_default() {
        let window = WindowSettings::default();
        assert_eq!(window.opacity_percent, 100);
        let opacity_factor = f32::from(window.opacity_percent) / 100.0;
        assert!((opacity_factor - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn test_window_settings_normalize_opacity_clamps_to_supported_range() {
        let mut window = WindowSettings { opacity_percent: 5 };
        window.normalize_opacity();
        assert_eq!(window.opacity_percent, MIN_WINDOW_OPACITY_PERCENT);

        window.opacity_percent = 150;
        window.normalize_opacity();
        assert_eq!(window.opacity_percent, 100);
    }

    // ── AutoStartSettings Tests ───────────────────────────────────

    #[test]
    fn test_autostart_settings_default() {
        let autostart = AutoStartSettings::default();
        assert!(!autostart.enabled);
    }

    // ── HotkeySettings Tests ──────────────────────────────────────

    // ── Language Tests ────────────────────────────────────────────

    #[test]
    fn test_settings_language_round_trip() {
        let mut settings = Settings::default();

        // Test various language codes
        let languages = vec!["en", "zh-CN", "ja", "fr", "de"];

        for lang_code in languages {
            settings.language = Language::new(lang_code);
            let toml = toml::to_string_pretty(&settings).unwrap();
            let loaded: Settings = toml::from_str(&toml).unwrap();
            assert_eq!(loaded.language.code(), lang_code);
        }
    }

    #[test]
    fn test_settings_theme_round_trip() {
        let mut settings = Settings::default();
        let themes = vec!["ropy-light", "ropy-dark", "custom-theme"];

        for theme_code in themes {
            settings.theme = ThemeId::new(theme_code);
            let toml = toml::to_string_pretty(&settings).unwrap();
            let loaded: Settings = toml::from_str(&toml).unwrap();
            assert_eq!(loaded.theme.code(), theme_code);
        }
    }

    // ── Integration-style Tests ───────────────────────────────────

    #[test]
    fn test_settings_serialization_format() {
        let settings = Settings::default();
        let toml = toml::to_string_pretty(&settings).unwrap();

        // Verify key sections exist (using table headers that are actually serialized)
        assert!(toml.contains("[hotkey]"), "Missing [hotkey] section");
        assert!(toml.contains("[storage]"), "Missing [storage] section");
        assert!(toml.contains("[autostart]"), "Missing [autostart] section");
        assert!(toml.contains("[update]"), "Missing [update] section");
        assert!(toml.contains("[preview]"), "Missing [preview] section");
        assert!(toml.contains("[confirm]"), "Missing [confirm] section");
        assert!(toml.contains("[layout]"), "Missing [layout] section");
        assert!(toml.contains("[window]"), "Missing [window] section");
        // Note: [theme] and [language] are serialized as inline tables, not section headers
        assert!(toml.contains("theme"), "Missing theme field");
        assert!(toml.contains("language"), "Missing language field");
    }
}

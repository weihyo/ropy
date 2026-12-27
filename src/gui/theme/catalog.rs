//! Validated theme snapshots. Only startup and explicit reload read user files.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use gpui_kit::{App, Global};
use rust_i18n::t;

use super::{ThemeAssets, ThemeDefinition, ThemeError, ThemeId, ThemeMode};
use crate::config::Settings;

fn is_valid_user_theme_stem(stem: &str) -> bool {
    !stem.is_empty()
        && stem
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(super) fn validate_user_theme_stem(id: &ThemeId) -> Option<&str> {
    id.code()
        .strip_prefix("user:")
        .filter(|stem| is_valid_user_theme_stem(stem))
}

// Catalog snapshots survive locale changes. Keep the arguments, not the
// translation (or the TOML parser's copy of the entire source file).
#[derive(Clone)]
enum Diagnostic {
    Missing(String),
    Directory(PathBuf),
    Filename(PathBuf),
    Read(PathBuf),
    Invalid(PathBuf, InvalidTheme),
}

#[derive(Clone)]
enum InvalidTheme {
    Color(&'static str, String),
    EmptyName,
    Toml(String),
}

impl Diagnostic {
    fn message(&self, locale: &str) -> String {
        match self {
            Self::Missing(id) => t!("themes_missing", locale = locale, theme = id),
            Self::Directory(path) => t!(
                "themes_directory_failed",
                locale = locale,
                path = path.display()
            ),
            Self::Filename(path) => t!(
                "themes_invalid_filename",
                locale = locale,
                file = path.display()
            ),
            Self::Read(path) => t!("themes_read_failed", locale = locale, file = path.display()),
            Self::Invalid(path, reason) => {
                let reason = match reason {
                    InvalidTheme::Color(field, value) => t!(
                        "themes_invalid_color",
                        locale = locale,
                        field = field,
                        value = value
                    ),
                    InvalidTheme::EmptyName => t!("themes_empty_name", locale = locale),
                    InvalidTheme::Toml(detail) => {
                        t!("themes_invalid_toml", locale = locale, detail = detail)
                    }
                };
                t!(
                    "themes_invalid_file",
                    locale = locale,
                    file = path.display(),
                    reason = reason
                )
            }
        }
        .into_owned()
    }
}

#[derive(Clone)]
#[expect(
    clippy::redundant_pub_crate,
    reason = "The theme module re-exports the catalog for application startup and rendering"
)]
pub(crate) struct ThemeCatalog {
    themes: BTreeMap<String, (ThemeDefinition, String)>,
    diagnostics: Vec<Diagnostic>,
}

impl Global for ThemeCatalog {}

impl Default for ThemeCatalog {
    fn default() -> Self {
        let themes = super::available_themes()
            .into_iter()
            .filter_map(|id| {
                let file = ThemeAssets::get(&format!("{}.toml", id.code()))?;
                let source = std::str::from_utf8(&file.data).ok()?.to_owned();
                let definition = ThemeDefinition::parse(&id, &source).ok()?;
                Some((id.code().to_owned(), (definition, source)))
            })
            .collect();
        Self {
            themes,
            diagnostics: Vec::new(),
        }
    }
}

impl ThemeCatalog {
    pub(crate) fn diagnostics(&self, locale: &str) -> impl ExactSizeIterator<Item = String> {
        self.diagnostics
            .iter()
            .map(move |issue| issue.message(locale))
    }

    pub(crate) fn insert(&mut self, definition: ThemeDefinition, source: String) {
        self.themes
            .insert(definition.id().code().to_owned(), (definition, source));
    }

    pub(crate) fn global(cx: &App) -> &Self {
        // Test and promotional windows use bundled themes without accessing user files.
        static BUNDLED: OnceLock<ThemeCatalog> = OnceLock::new();
        cx.try_global::<Self>()
            .unwrap_or_else(|| BUNDLED.get_or_init(Self::default))
    }

    pub(crate) fn definitions(&self) -> impl Iterator<Item = &ThemeDefinition> {
        self.themes.values().map(|(definition, _)| definition)
    }

    pub(crate) fn get(&self, id: &ThemeId) -> Option<&ThemeDefinition> {
        self.themes.get(id.code()).map(|(definition, _)| definition)
    }

    pub(crate) fn source(&self, id: &ThemeId) -> Option<&str> {
        self.themes
            .get(id.code())
            .map(|(_, source)| source.as_str())
    }

    pub(crate) fn for_mode(&self, selected: &ThemeId, mode: ThemeMode) -> ThemeId {
        if self.get(selected).is_some_and(|theme| theme.mode() == mode) {
            selected.clone()
        } else {
            ThemeId::new(match mode {
                ThemeMode::Light => "ropy-light",
                ThemeMode::Dark => "ropy-dark",
            })
        }
    }

    pub(crate) fn resolve(&self, settings: &Settings, system_mode: ThemeMode) -> ThemeId {
        if !settings.appearance.follow_system {
            return if self.get(&settings.theme).is_some() {
                settings.theme.clone()
            } else {
                self.for_mode(&settings.theme, system_mode)
            };
        }
        let selected = match system_mode {
            ThemeMode::Light => &settings.appearance.light_theme,
            ThemeMode::Dark => &settings.appearance.dark_theme,
        };
        self.for_mode(selected, system_mode)
    }

    pub(crate) fn set_follow_system(
        &self,
        settings: &mut Settings,
        enabled: bool,
        mode: ThemeMode,
    ) {
        if settings.appearance.follow_system && !enabled {
            settings.theme = self.resolve(settings, mode);
        }
        settings.appearance.follow_system = enabled;
    }

    /// Keep previously valid files on read/parse failure or deletion, until restart.
    pub(crate) fn reload(mut self, directory: &Path) -> Self {
        self.diagnostics.clear();
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                for id in self.themes.keys().filter(|id| id.starts_with("user:")) {
                    self.diagnostics.push(Diagnostic::Missing(id.clone()));
                }
                return self;
            }
            Err(error) => {
                tracing::warn!(%error, path = %directory.display(), "cannot read theme directory");
                self.diagnostics
                    .push(Diagnostic::Directory(directory.to_path_buf()));
                return self;
            }
        };
        let mut seen = std::collections::BTreeSet::new();
        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => paths.push(entry.path()),
                Err(error) => {
                    tracing::warn!(%error, "cannot read theme entry");
                    self.diagnostics
                        .push(Diagnostic::Directory(directory.to_path_buf()));
                }
            }
        }
        paths.sort();
        for path in paths {
            if path.extension().is_none_or(|extension| extension != "toml") {
                continue;
            }
            let Some(stem) = path
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|stem| is_valid_user_theme_stem(stem))
            else {
                self.diagnostics.push(Diagnostic::Filename(path));
                continue;
            };
            let id = ThemeId::new(format!("user:{stem}"));
            seen.insert(id.code().to_owned());
            let source = match std::fs::read_to_string(&path) {
                Ok(source) => source,
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "cannot read user theme");
                    self.diagnostics.push(Diagnostic::Read(path));
                    continue;
                }
            };
            match ThemeDefinition::parse(&id, &source) {
                Ok(definition) => {
                    self.themes
                        .insert(id.code().to_owned(), (definition, source));
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "invalid user theme");
                    let reason = match error {
                        ThemeError::InvalidColor { field, value, .. } => {
                            InvalidTheme::Color(field, value)
                        }
                        ThemeError::EmptyName => InvalidTheme::EmptyName,
                        ThemeError::ParseToml { source, .. } => {
                            InvalidTheme::Toml(source.message().to_owned())
                        }
                        _ => {
                            self.diagnostics.push(Diagnostic::Read(path));
                            continue;
                        }
                    };
                    self.diagnostics.push(Diagnostic::Invalid(path, reason));
                }
            }
        }
        for id in self
            .themes
            .keys()
            .filter(|id| id.starts_with("user:") && !seen.contains(*id))
        {
            self.diagnostics.push(Diagnostic::Missing(id.clone()));
        }
        self
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "Catalog tests must create and read theme files in an isolated directory"
    )]
    use super::*;

    const DARK: &str = include_str!("../../../assets/themes/ropy-dark.toml");

    #[test]
    fn test_catalog_user_theme_keeps_builtin_identity_and_resolves_appearance() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("ropy-dark.toml"),
            DARK.replace("#2d2d2d", "#123456"),
        )
        .unwrap();
        let catalog = ThemeCatalog::default().reload(directory.path());
        let id = ThemeId::new("user:ropy-dark");
        assert_eq!(catalog.get(&id).unwrap().palette().background, 0x0012_3456);
        assert_eq!(
            catalog
                .get(&ThemeId::new("ropy-dark"))
                .unwrap()
                .palette()
                .background,
            0x002d_2d2d
        );
        assert_eq!(catalog.for_mode(&id, ThemeMode::Dark), id);
        assert_eq!(catalog.for_mode(&id, ThemeMode::Light).code(), "ropy-light");
        let mut settings = Settings::default();
        settings.theme = id.clone();
        assert_eq!(catalog.resolve(&settings, ThemeMode::Light), id);
        settings.appearance.follow_system = true;
        settings.appearance.dark_theme = id.clone();
        assert_eq!(catalog.resolve(&settings, ThemeMode::Dark), id);
        assert_eq!(
            catalog.resolve(&settings, ThemeMode::Light).code(),
            "ropy-light"
        );
    }

    #[test]
    fn test_catalog_reload_replaces_valid_content_and_retains_invalid_or_missing_content() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("night.toml");
        let id = ThemeId::new("user:night");
        std::fs::write(&path, DARK).unwrap();
        let catalog = ThemeCatalog::default().reload(directory.path());
        std::fs::write(
            &path,
            DARK.replace("Ropy Dark", "New name")
                .replace("#2d2d2d", "#123456"),
        )
        .unwrap();
        let catalog = catalog.reload(directory.path());
        assert_eq!(catalog.get(&id).unwrap().name(), "New name");
        assert_eq!(catalog.get(&id).unwrap().palette().background, 0x0012_3456);
        let source = catalog.source(&id).unwrap().to_owned();
        std::fs::write(&path, "not valid TOML").unwrap();
        let catalog = catalog.reload(directory.path());
        assert_eq!(catalog.source(&id), Some(source.as_str()));
        assert_eq!(catalog.diagnostics.len(), 1);
        assert!(
            catalog
                .diagnostics("en")
                .next()
                .unwrap()
                .contains("Check the TOML fields")
        );
        assert!(
            catalog
                .diagnostics("zh-CN")
                .next()
                .unwrap()
                .contains("请检查 TOML 字段")
        );
        std::fs::remove_file(&path).unwrap();
        let catalog = catalog.reload(directory.path());
        assert_eq!(catalog.source(&id), Some(source.as_str()));
        assert_eq!(catalog.diagnostics.len(), 1);
        // A fresh process has no last valid copy and must fall back without rewriting the choice.
        let fresh = ThemeCatalog::default().reload(directory.path());
        let mut settings = Settings::default();
        settings.theme = id.clone();
        assert_eq!(
            fresh.resolve(&settings, ThemeMode::Dark).code(),
            "ropy-dark"
        );
        assert_eq!(settings.theme, id);
    }

    #[test]
    fn test_catalog_bad_files_do_not_hide_valid_files_or_read_nested_paths() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("good.toml"), DARK).unwrap();
        std::fs::write(directory.path().join("broken.toml"), "broken").unwrap();
        std::fs::write(directory.path().join("Wrong.toml"), DARK).unwrap();
        std::fs::create_dir(directory.path().join("nested")).unwrap();
        std::fs::write(directory.path().join("nested/hidden.toml"), DARK).unwrap();
        let catalog = ThemeCatalog::default().reload(directory.path());
        assert!(catalog.get(&ThemeId::new("user:good")).is_some());
        assert!(catalog.get(&ThemeId::new("user:broken")).is_none());
        assert!(catalog.get(&ThemeId::new("user:Wrong")).is_none());
        assert!(catalog.get(&ThemeId::new("user:nested/hidden")).is_none());
        assert_eq!(catalog.diagnostics.len(), 2);
        let catalog = catalog.reload(&directory.path().join("good.toml"));
        assert!(catalog.get(&ThemeId::new("user:good")).is_some());
        assert_eq!(catalog.diagnostics.len(), 1);
    }
}

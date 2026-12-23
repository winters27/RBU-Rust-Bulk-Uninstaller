use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::error::ProviderError;
use crate::model::{AppEntry, AppSource, QuietSupport};
use crate::package_id::{normalize_kb_id, wusa_uninstall_kb_command};
use crate::ports::{AppProvider, WindowsUpdateInfo, WindowsUpdateSource};

const PUBLISHER: &str = "Microsoft Corporation";

/// Maps removable Windows updates to wusa-backed uninstall entries.
pub struct WindowsUpdateProvider {
    source: Arc<dyn WindowsUpdateSource>,
    windows_dir: Option<PathBuf>,
}

impl WindowsUpdateProvider {
    pub fn new(source: Arc<dyn WindowsUpdateSource>, windows_dir: Option<PathBuf>) -> Self {
        Self {
            source,
            windows_dir,
        }
    }
}

impl AppProvider for WindowsUpdateProvider {
    fn name(&self) -> &'static str {
        "windows-update"
    }

    fn discover(&self) -> Result<Vec<AppEntry>, ProviderError> {
        let updates = self.source.updates()?;
        let Some(windows_dir) = self.windows_dir.as_deref() else {
            return Ok(Vec::new());
        };

        let mut apps: Vec<AppEntry> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for update in updates {
            if !update.removable {
                continue;
            }
            let Some(kb) = normalize_kb_id(&update.kb) else {
                tracing::warn!(kb = %update.kb, "skipping Windows update with an invalid KB id");
                continue;
            };
            let Some(uninstall_string) = wusa_uninstall_kb_command(windows_dir, &kb, false) else {
                continue;
            };
            let Some(quiet_uninstall_string) = wusa_uninstall_kb_command(windows_dir, &kb, true)
            else {
                continue;
            };

            let display_name = update_display_name(&kb, &update);
            if let Some(&index) = seen.get(&kb) {
                let existing = &mut apps[index];
                if existing.install_date.is_none() {
                    existing.install_date = update.install_date;
                }
                if existing.display_name == kb || existing.display_name.ends_with("Windows Update")
                {
                    existing.display_name = display_name;
                }
                continue;
            }

            let mut app = AppEntry::new(
                format!("winupdate:{kb}"),
                display_name,
                AppSource::WindowsUpdate,
            );
            app.publisher = Some(PUBLISHER.into());
            app.install_date = update.install_date;
            app.uninstall_string = Some(uninstall_string);
            app.quiet_uninstall_string = Some(quiet_uninstall_string);
            app.quiet_support = QuietSupport::Supported;
            app.is_system_component = true;
            seen.insert(kb, apps.len());
            apps.push(app);
        }
        Ok(apps)
    }
}

fn update_display_name(kb: &str, update: &WindowsUpdateInfo) -> String {
    let title = update
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty());
    let category = update
        .classification
        .as_deref()
        .map(str::trim)
        .filter(|category| !category.is_empty());

    let mut name = match (title, category) {
        (Some(title), _)
            if title
                .to_ascii_lowercase()
                .contains(&kb.to_ascii_lowercase()) =>
        {
            title.to_string()
        }
        (Some(title), _) => format!("{kb} - {title}"),
        (None, Some(category)) => format!("{kb} - {category}"),
        (None, None) => format!("{kb} - Windows Update"),
    };
    if let Some(category) = category {
        if !name
            .to_ascii_lowercase()
            .contains(&category.to_ascii_lowercase())
        {
            name = format!("{name} ({category})");
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    struct FakeUpdates(Vec<WindowsUpdateInfo>);

    impl WindowsUpdateSource for FakeUpdates {
        fn updates(&self) -> Result<Vec<WindowsUpdateInfo>, ProviderError> {
            Ok(self.0.clone())
        }
    }

    fn update(
        kb: &str,
        title: Option<&str>,
        classification: Option<&str>,
        removable: bool,
    ) -> WindowsUpdateInfo {
        WindowsUpdateInfo {
            kb: kb.into(),
            title: title.map(str::to_owned),
            classification: classification.map(str::to_owned),
            install_date: None,
            removable,
        }
    }

    fn provider(items: Vec<WindowsUpdateInfo>) -> WindowsUpdateProvider {
        WindowsUpdateProvider::new(
            Arc::new(FakeUpdates(items)),
            Some(PathBuf::from(r"C:\Windows")),
        )
    }

    #[test]
    fn normalizes_and_deduplicates_kb_ids() {
        let mut first = update(
            "kb05043076",
            Some("Security Update"),
            Some("Security Update"),
            true,
        );
        first.install_date =
            Some(time::Date::from_calendar_date(2025, Month::September, 9).unwrap());
        let apps = provider(vec![
            first,
            update("KB5043076", Some("Duplicate title"), None, true),
            update("5043076", None, None, true),
        ])
        .discover()
        .unwrap();

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "winupdate:KB5043076");
        assert_eq!(apps[0].display_name, "KB5043076 - Security Update");
        assert_eq!(apps[0].publisher.as_deref(), Some("Microsoft Corporation"));
        assert_eq!(apps[0].source, AppSource::WindowsUpdate);
        assert_eq!(
            apps[0].install_date,
            Some(time::Date::from_calendar_date(2025, Month::September, 9).unwrap())
        );
        assert!(apps[0].is_system_component);
        assert_eq!(apps[0].quiet_support, QuietSupport::Supported);
    }

    #[test]
    fn excludes_non_removable_and_invalid_kb_updates() {
        let apps = provider(vec![
            update("KB5000001", Some("Permanent SSU"), Some("Update"), false),
            update("KB5000002", Some("Good Update"), Some("Update"), true),
            update("KB5000003x", Some("Injected"), Some("Update"), true),
            update("KB;calc", Some("Injected"), Some("Update"), true),
            update("KB", Some("Missing digits"), Some("Update"), true),
        ])
        .discover()
        .unwrap();

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].id, "winupdate:KB5000002");
        assert_eq!(apps[0].display_name, "KB5000002 - Good Update");
    }

    #[test]
    fn builds_system32_wusa_commands_with_norestart_and_quiet_switch() {
        let apps = provider(vec![update("KB5043076", None, None, true)])
            .discover()
            .unwrap();
        assert_eq!(
            apps[0].uninstall_string.as_deref(),
            Some(r#""C:\Windows\System32\wusa.exe" /uninstall /kb:5043076 /norestart"#)
        );
        assert_eq!(
            apps[0].quiet_uninstall_string.as_deref(),
            Some(r#""C:\Windows\System32\wusa.exe" /uninstall /kb:5043076 /norestart /quiet"#)
        );
    }
}

//! Windows startup entries: Run/RunOnce registry values, Startup folders, and
//! logon/boot/registration scheduled tasks.

mod backup;
mod folder;
mod registry;
mod targets;
mod tasks;

use std::path::{Component, Path, PathBuf};

use rbu_core::{
    StartupEntry, StartupError, StartupListing, StartupScope, StartupStore, SystemPaths,
};

pub use folder::startup_file;
use folder::StartupFolders;
use registry::RegistryStartup;
pub use targets::package_family;
use tasks::TaskStartup;
pub use tasks::{current_user_sid, task_references, Win32TaskFolders};

fn local_file_exists(path: &Path) -> Option<bool> {
    use crate::local_file::{resolve_local_file, LocalFile};
    Some(resolve_local_file(path, 8)? != LocalFile::Missing)
}

/// Access errors and non-local paths do not prove a startup target is absent.
pub fn confirmed_missing(path: &Path) -> bool {
    local_file_exists(path) == Some(false)
}

/// Re-evaluate the target after its startup entry is gone. A new
/// version can have a different path but still register the same family.
pub fn missing_launcher_target(entry: &StartupEntry) -> Option<PathBuf> {
    let launcher = entry.launch_path.as_ref()?.to_str()?;
    if entry.scope != StartupScope::User {
        return None;
    }
    let command = rbu_core::util::expand_env_vars(&entry.command);
    let arguments = command
        .trim_start()
        .trim_start_matches('"')
        .strip_prefix(launcher)?
        .trim_start_matches('"')
        .trim_start();
    let mut check = entry.clone();
    check.launch_path = None;
    check.missing_target = None;
    targets::resolve_task(&mut check, launcher, "", arguments);
    targets::check_package(&mut check, targets::package_installed);
    check.launch_path?;
    check.missing_target
}

pub struct Win32StartupStore {
    backup_root: Option<PathBuf>,
    registry: RegistryStartup,
    folders: StartupFolders,
    tasks: TaskStartup,
}

impl Win32StartupStore {
    pub fn new(paths: &SystemPaths) -> Self {
        Self {
            backup_root: paths
                .local_appdata
                .as_ref()
                .map(|dir| dir.join("rbu").join("startup-backups")),
            registry: RegistryStartup::new(),
            folders: StartupFolders::new(paths),
            tasks: TaskStartup::new(),
        }
    }
}

impl StartupStore for Win32StartupStore {
    fn entries(&self) -> StartupListing {
        let mut listing = merge([
            self.registry.entries(),
            self.folders.entries(),
            self.tasks.entries(),
        ]);
        for entry in &mut listing.entries {
            if matches!(
                entry.source,
                rbu_core::StartupSource::Run | rbu_core::StartupSource::RunOnce
            ) {
                targets::resolve_command(entry);
                if entry.launch_path.is_some() {
                    entry.missing_target = missing_launcher_target(entry);
                    continue;
                }
            }
            targets::check_package(entry, targets::package_installed);
        }
        listing
    }

    fn set_enabled(&self, entry: &StartupEntry, enabled: bool) -> Result<(), StartupError> {
        match entry.source {
            rbu_core::StartupSource::Run | rbu_core::StartupSource::RunOnce => {
                self.registry.set_enabled(entry, enabled)
            }
            rbu_core::StartupSource::StartupFolder => self.folders.set_enabled(entry, enabled),
            rbu_core::StartupSource::ScheduledTask => self.tasks.set_enabled(entry, enabled),
        }
    }

    fn delete(&self, entry: &StartupEntry) -> Result<(), StartupError> {
        let root = self
            .backup_root
            .as_deref()
            .ok_or_else(|| StartupError::new(0, "Startup backup directory is unavailable."))?;
        match entry.source {
            rbu_core::StartupSource::Run | rbu_core::StartupSource::RunOnce => {
                self.registry.delete(entry, root)
            }
            rbu_core::StartupSource::StartupFolder => self.folders.delete(entry, root),
            rbu_core::StartupSource::ScheduledTask => self.tasks.delete(entry, root),
        }
    }
}

fn merge<const N: usize>(listings: [StartupListing; N]) -> StartupListing {
    let mut merged = StartupListing::default();
    for listing in listings {
        merged.entries.extend(listing.entries);
        merged.failures.extend(listing.failures);
    }
    merged
}

/// Startup scope a task definition file declares.
///
/// The leftover scanner reports scheduled tasks by the XML file under
/// `%SystemRoot%\System32\Tasks`, so the caller has the definition long before
/// it has a Task Scheduler COM object. This reuses the exact principal rules
/// the startup listing applies, so both surfaces agree on "machine".
pub fn scheduled_task_scope(xml: &str) -> StartupScope {
    tasks::task_scope(xml)
}

/// Task Scheduler path (`\Vendor\Updater`) for a definition file under
/// `tasks_root`.
///
/// `None` when the file is not inside the tasks root or the relative path
/// contains a `.`/`..` component, so a crafted path can never address a folder
/// outside the task tree.
pub fn scheduled_task_location(tasks_root: &Path, task_file: &Path) -> Option<String> {
    let relative = strip_prefix_ignore_case(task_file, tasks_root)?;
    let mut parts: Vec<String> = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("\\{}", parts.join("\\")))
}

/// Windows paths compare case-insensitively, and the tasks root is read from a
/// different place than the scanned file, so the prefix match must not be
/// byte-exact. The returned path keeps the file's own casing, because the Task
/// Scheduler path is case-sensitive in the task's display name.
fn strip_prefix_ignore_case(path: &Path, prefix: &Path) -> Option<PathBuf> {
    if let Ok(relative) = path.strip_prefix(prefix) {
        return Some(relative.to_path_buf());
    }
    let text = path.to_string_lossy();
    let lowered_text = text.to_ascii_lowercase();
    let lowered_prefix = prefix.to_string_lossy().to_ascii_lowercase();
    if !lowered_text.starts_with(&lowered_prefix) {
        return None;
    }
    // Slice the original string so the caller keeps the real casing.
    let remainder = &text[lowered_prefix.len().min(text.len())..];
    // A string prefix is not a path prefix: `...\TasksOther\...` must not
    // match the `...\Tasks` root. Require a separator boundary on one side.
    let prefix_ends_with_separator =
        lowered_prefix.ends_with('\\') || lowered_prefix.ends_with('/');
    let remainder_starts_with_separator = remainder.starts_with('\\') || remainder.starts_with('/');
    if !prefix_ends_with_separator && !remainder_starts_with_separator {
        return None;
    }
    let remainder = remainder.trim_start_matches(['\\', '/']);
    if remainder.is_empty() {
        return None;
    }
    Some(PathBuf::from(remainder))
}

#[cfg(test)]
mod tests {
    use super::{scheduled_task_location, scheduled_task_scope};
    use rbu_core::StartupScope;
    use std::path::Path;

    const MACHINE_TASK: &str = r#"<?xml version="1.0"?>
<Task><Principals><Principal id="Author"><UserId>S-1-5-18</UserId></Principal></Principals></Task>"#;
    const USER_TASK: &str = r#"<?xml version="1.0"?>
<Task><Principals><Principal id="Author"><UserId>DOMAIN\azizm</UserId></Principal></Principals></Task>"#;

    #[test]
    fn scope_reuses_the_startup_listing_principal_rules() {
        assert_eq!(scheduled_task_scope(MACHINE_TASK), StartupScope::Machine);
        // The signed-in account classifies as user-scoped for its own tasks.
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "someone".into());
        let xml = USER_TASK.replace("azizm", &user);
        assert_eq!(scheduled_task_scope(&xml), StartupScope::User);
        // A definition with no principal cannot be proven user-scoped.
        assert_eq!(scheduled_task_scope("<Task/>"), StartupScope::Machine);
    }

    #[test]
    fn location_is_relative_to_the_tasks_root() {
        let root = Path::new(r"C:\Windows\System32\Tasks");
        assert_eq!(
            scheduled_task_location(root, Path::new(r"C:\Windows\System32\Tasks\Vendor\Updater")),
            Some(r"\Vendor\Updater".to_owned())
        );
        // Case differences must not break the match.
        assert_eq!(
            scheduled_task_location(root, Path::new(r"c:\windows\system32\tasks\Plain")),
            Some(r"\Plain".to_owned())
        );
        // A root carrying its own trailing separator, and forward slashes,
        // are still inside the root.
        assert_eq!(
            scheduled_task_location(
                Path::new(r"C:\Windows\System32\Tasks\"),
                Path::new(r"C:\Windows\System32\Tasks\Vendor\Updater")
            ),
            Some(r"\Vendor\Updater".to_owned())
        );
        assert_eq!(
            scheduled_task_location(root, Path::new("C:/Windows/System32/Tasks/Vendor/Updater")),
            Some(r"\Vendor\Updater".to_owned())
        );
    }

    #[test]
    fn location_refuses_files_outside_the_tasks_root() {
        let root = Path::new(r"C:\Windows\System32\Tasks");
        // A sibling whose name merely starts with the root name is outside it.
        assert_eq!(
            scheduled_task_location(root, Path::new(r"C:\Windows\System32\TasksOther\Updater")),
            None
        );
        assert_eq!(
            scheduled_task_location(root, Path::new(r"c:\windows\system32\tasks2\Updater")),
            None
        );
        assert_eq!(
            scheduled_task_location(root, Path::new(r"C:\Windows\System32\drivers\etc\hosts")),
            None
        );
        assert_eq!(
            scheduled_task_location(root, Path::new(r"C:\Windows\System32\Tasks")),
            None
        );
    }
}

//! Read-only startup target discovery on the listing worker.

use std::path::{Path, PathBuf};

use rbu_core::util::{exe_path_from_command, expand_env_vars};
use rbu_core::StartupEntry;

use super::local_file_exists;

fn expanded(value: &str) -> PathBuf {
    PathBuf::from(expand_env_vars(value.trim().trim_matches('"')))
}

fn resolve(entry: &mut StartupEntry, mut path: PathBuf, dir: &str) {
    let absolute = path.is_absolute();
    if !absolute {
        if !dir.is_empty() {
            let mut local = expanded(dir).join(&path);
            if local.extension().is_none() {
                local.set_extension("exe");
            }
            if local_file_exists(&local) == Some(true) {
                entry.launch_path = Some(local);
                return;
            }
        }
        // A working directory does not imply a bare executable is stored
        // there. It may be resolved by Windows through its search path.
        if path.components().count() == 1 {
            // Never search the RBU working directory or execute a command.
            let Some(root) = std::env::var_os("SystemRoot") else {
                return;
            };
            let system = PathBuf::from(root).join("System32");
            path = match path.to_string_lossy().to_ascii_lowercase().as_str() {
                "powershell" | "powershell.exe" => {
                    system.join(r"WindowsPowerShell\v1.0\powershell.exe")
                }
                "cmd" | "cmd.exe" => system.join("cmd.exe"),
                "wscript.exe" | "cscript.exe" | "rundll32.exe" => system.join(path),
                _ => return,
            };
        }
    }
    if !path.is_absolute() || path.to_string_lossy().contains('%') {
        return;
    }
    let inferred = path.extension().is_none();
    if inferred {
        path.set_extension("exe");
    }
    match local_file_exists(&path) {
        Some(true) => entry.launch_path = Some(path),
        Some(false) if absolute && !inferred => entry.missing_target = Some(path),
        _ => {}
    }
}

pub(super) fn resolve_folder_target(entry: &mut StartupEntry, path: PathBuf) {
    resolve(entry, path, "");
}

pub(super) fn resolve_command(entry: &mut StartupEntry) {
    let command = expand_env_vars(entry.command.trim());
    if let Some(quoted) = command.strip_prefix('"') {
        if quoted.contains('"') {
            if let Some(path) = exe_path_from_command(&command) {
                resolve(entry, path, "");
            }
        }
        return;
    }
    // An unquoted Run value can include spaces or another executable in its
    // arguments. A best guess is sufficient for artwork, never for "missing".
    let lower = command.to_ascii_lowercase();
    let Some(end) = lower
        .match_indices(".exe")
        .map(|(i, _)| i + 4)
        .find(|&i| lower[i..].chars().next().is_none_or(char::is_whitespace))
    else {
        return;
    };
    let candidate = &command[..end];
    if candidate.contains(char::is_whitespace)
        && local_file_exists(Path::new(candidate)) != Some(true)
    {
        return;
    }
    resolve(entry, PathBuf::from(candidate), "");
}

pub(super) fn resolve_task(entry: &mut StartupEntry, command: &str, dir: &str, args: &str) {
    if command.trim().is_empty() {
        return;
    }
    if entry.scope == rbu_core::StartupScope::Machine
        && [command, dir].iter().any(|v| {
            let value = v.to_ascii_lowercase();
            ["%localappdata%", "%appdata%", "%userprofile%"]
                .iter()
                .any(|name| value.contains(name))
        })
    {
        return;
    }
    resolve(entry, expanded(command), dir);
    check_launcher_argument(entry, args);
}

// Require a quoted, local executable. For classic desktop apps the filename
// must also identify the same product as the launcher.
fn check_launcher_argument(entry: &mut StartupEntry, args: &str) {
    let Some(launcher) = &entry.launch_path else {
        return;
    };
    let Some(filename) = launcher.file_name().and_then(|s| s.to_str()) else {
        return;
    };
    let product = rbu_core::junk::launcher_product(filename);
    if product.is_none() && !filename.to_ascii_lowercase().ends_with("launcher.exe") {
        return;
    }
    let Some((arg, _)) = args
        .trim_start()
        .strip_prefix('"')
        .and_then(|s| s.split_once('"'))
    else {
        return;
    };
    let target = Path::new(arg);
    if target
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        && target.is_absolute()
        && !arg.contains('%')
        && (target
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps"))
            || product.is_some_and(|name| {
                target
                    .file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(name.as_str()))
            }))
        && local_file_exists(target) == Some(false)
    {
        entry.missing_target = Some(target.to_owned());
    }
}

pub fn package_family(name: &str) -> Option<String> {
    let fields: Vec<_> = name.split('_').collect();
    match fields.as_slice() {
        [name, _, _, _, publisher] if !name.is_empty() && !publisher.is_empty() => {
            Some(format!("{name}_{publisher}"))
        }
        _ => None,
    }
}

/// A versioned WindowsApps path can disappear during a package update. Query
/// the current user's registrations after leaving Task Scheduler's STA.
pub(super) fn check_package(
    entry: &mut StartupEntry,
    installed: impl FnOnce(&str) -> Option<bool>,
) {
    let Some(path) = &entry.missing_target else {
        return;
    };
    let mut parts = path.components();
    if !parts.any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps")) {
        return;
    }
    let family = parts
        .next()
        .and_then(|part| part.as_os_str().to_str())
        .and_then(package_family);
    if entry.scope != rbu_core::StartupScope::User
        || family.as_deref().and_then(installed) != Some(false)
    {
        entry.missing_target = None;
    }
}

pub(super) fn package_installed(family: &str) -> Option<bool> {
    use windows::core::HSTRING;
    use windows::Management::Deployment::PackageManager;
    crate::winrt::initialize_mta();
    let manager = PackageManager::new().ok()?;
    let packages = manager.FindPackagesByUserSecurityId(&HSTRING::new()).ok()?;
    let iter = packages.First().ok()?;
    while iter.HasCurrent().ok()? {
        let id = iter.Current().ok()?.Id().ok()?;
        if id
            .FamilyName()
            .ok()?
            .to_string()
            .eq_ignore_ascii_case(family)
        {
            return Some(true);
        }
        iter.MoveNext().ok()?;
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbu_core::{StartupScope, StartupSource};

    fn task() -> StartupEntry {
        StartupEntry::new(
            "Example",
            "original",
            StartupSource::ScheduledTask,
            StartupScope::User,
            true,
            r"\Demo",
        )
    }

    #[test]
    fn startup_task_uses_its_own_directory_and_preserves_the_registration() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("FanControl.exe");
        std::fs::write(&path, []).unwrap();
        let mut entry = task();
        resolve_task(&mut entry, "FanControl", &root.path().to_string_lossy(), "");
        assert_eq!(entry.launch_path, Some(path));
        assert_eq!(entry.id, task().id);
        assert_eq!(entry.command, "original");
        assert_eq!(entry.missing_target, None);
    }

    #[test]
    fn startup_disabled_shortcut_checks_its_destination() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("Example.exe");
        for exists in [false, true] {
            if exists {
                std::fs::write(&target, []).unwrap();
            }
            let mut entry = StartupEntry::new(
                "Example.lnk",
                "Example.lnk",
                StartupSource::StartupFolder,
                StartupScope::User,
                false,
                "Startup",
            );
            resolve_folder_target(&mut entry, target.clone());
            assert_eq!(entry.missing_target.is_some(), !exists);
            assert_eq!(entry.launch_path.is_some(), exists);
        }
    }

    #[test]
    fn startup_run_does_not_mistake_a_later_argument_or_directory_for_a_missing_exe() {
        let root = tempfile::tempdir().unwrap();
        let mut entry = task();
        entry.source = StartupSource::Run;
        entry.command = format!(r"{}\agent --child worker.exe", root.path().display());
        resolve_command(&mut entry);
        assert!(entry.missing_target.is_none());
        let path = root.path().join(r"my.executor\run.exe");
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        std::fs::write(&path, []).unwrap();
        entry.command = format!("{} --flag", path.display());
        resolve_command(&mut entry);
        assert_eq!(entry.launch_path, Some(path));
    }

    #[test]
    fn startup_bare_powershell_with_working_directory_uses_the_system_host() {
        let mut entry = task();
        let dir = tempfile::tempdir().unwrap();
        resolve_task(
            &mut entry,
            "powershell.exe",
            &dir.path().to_string_lossy(),
            "",
        );
        assert!(entry.missing_target.is_none());
        assert!(entry
            .launch_path
            .is_some_and(|p| p.ends_with(r"WindowsPowerShell\v1.0\powershell.exe")));
    }

    #[test]
    fn startup_missing_requires_a_concrete_local_path() {
        for command in [
            "example.exe",
            r"\\host\share\app.exe",
            r"%UNKNOWN_STARTUP_ROOT%\app.exe",
        ] {
            let mut entry = task();
            resolve_task(&mut entry, command, r"C:\NoSuchFolder", "");
            assert_eq!(entry.missing_target, None);
        }
        let root = tempfile::tempdir().unwrap();
        let mut entry = task();
        let path = root.path().join("missing.exe");
        resolve_task(&mut entry, &path.to_string_lossy(), "", "");
        assert_eq!(entry.missing_target, Some(path));
    }

    #[test]
    fn startup_package_versions_and_failed_lookups_are_not_missing_apps() {
        for installed in [Some(true), Some(false), None] {
            let mut entry = task();
            entry.missing_target =
                Some(r"C:\Program Files\WindowsApps\Example.Demo_2.1.0.0_x64__abc\demo.exe".into());
            check_package(&mut entry, |family| {
                assert_eq!(family, "Example.Demo_abc");
                installed
            });
            assert_eq!(entry.missing_target.is_some(), installed == Some(false));
        }
    }

    #[test]
    fn startup_desktop_helper_requires_a_specific_missing_executable() {
        let root = tempfile::tempdir().unwrap();
        let launcher = root.path().join("Example Notes.LoginHelper.exe");
        std::fs::write(&launcher, []).unwrap();
        let mut entry = task();
        for arg in ["Other.exe", "Example Notes.txt", "Example Notes.exe"] {
            let target = root.path().join(arg);
            resolve_task(
                &mut entry,
                &launcher.to_string_lossy(),
                "",
                &format!(r#""{}""#, target.display()),
            );
            assert_eq!(entry.missing_target.is_some(), arg == "Example Notes.exe");
        }
    }

    #[test]
    fn startup_launcher_can_survive_its_packaged_target() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Demo.StartupLauncher.exe");
        std::fs::write(&path, []).unwrap();
        let target = root.path().join(r"WindowsApps\Demo_1.0\Demo.exe");
        let mut entry = task();
        resolve_task(
            &mut entry,
            &path.to_string_lossy(),
            "",
            &format!(r#""{}" --silent"#, target.display()),
        );
        assert_eq!(entry.launch_path, Some(path));
        assert_eq!(entry.missing_target, Some(target));
    }
}

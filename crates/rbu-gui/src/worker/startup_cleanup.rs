//! Startup registration evidence stays on the worker across review and rescan.
use super::*;
use rbu_core::util::{exe_path_from_command, path_is_within};
use rbu_core::JunkReport;

#[derive(Default)]
pub(super) struct Scan {
    tracked: Vec<StartupEntry>,
    products: Vec<String>,
    removed: Vec<StartupEntry>,
    pub(super) linked: Vec<StartupEntry>,
    pub(super) sources: Vec<AppEntry>,
}

fn target(entry: &StartupEntry) -> Option<PathBuf> {
    entry
        .launch_path
        .clone()
        .or_else(|| exe_path_from_command(&entry.command))
}

fn matches_app(entry: &StartupEntry, app: &AppEntry, owners: &InstallOwnerIndex) -> bool {
    let Some(exe) = target(entry) else {
        return false;
    };
    if entry.is_shared_host(&exe) {
        return false;
    }
    if let Some(family) = app
        .id
        .strip_prefix("appx:")
        .and_then(rbu_win32::startup::package_family)
    {
        let command = entry.command.to_ascii_lowercase();
        if command
            .split_once(r"\windowsapps\")
            .and_then(|(_, rest)| rest.split_once('\\'))
            .and_then(|(name, _)| rbu_win32::startup::package_family(name))
            .is_some_and(|found| found.eq_ignore_ascii_case(&family))
        {
            return true;
        }
    }
    owners
        .unique_owner_of(&exe)
        .is_some_and(|(id, _)| id == app.id)
}

fn orphaned(entry: &StartupEntry, tracked: &[StartupEntry]) -> bool {
    tracked.iter().any(|old| {
        old.id == entry.id
            && old.command == entry.command
            && old.scope == entry.scope
            && (entry.missing_target.is_some()
                || (entry.launch_path.is_none()
                    && old.launch_path.as_deref().is_some_and(|path| {
                        !normalize_path_key(path).contains(r"\windowsapps\")
                            && rbu_win32::startup::confirmed_missing(path)
                    })))
    })
}

fn referenced(path: &Path, entries: &[StartupEntry]) -> bool {
    let key = normalize_path_key(path);
    let prefix = format!("{key}\\");
    entries.iter().any(|entry| {
        target(entry).is_some_and(|p| path_is_within(&normalize_path_key(&p), &key))
            || entry
                .command
                .to_ascii_lowercase()
                .replace('/', r"\")
                .contains(&prefix)
    })
}

/// A task pointing at an arbitrary executable does not make its parent disposable.
/// Require a dedicated product launcher, a matching directory and an explicit
/// application target. No command argument is used as a deletion path.
fn launcher<'a>(
    entry: &'a StartupEntry,
    program_data: &Path,
    sid: Option<&str>,
) -> Option<(&'a Path, String)> {
    if entry.scope != StartupScope::User || entry.source == StartupSource::StartupFolder {
        return None;
    }
    let path = entry.launch_path.as_deref()?;
    let directory = path.parent()?;
    if directory.parent()? != program_data {
        return None;
    }
    let product = rbu_core::junk::launcher_product(path.file_name()?.to_str()?)?;
    let leaf = directory.file_name()?.to_str()?.to_lowercase();
    if !rbu_core::junk::launcher_directory(&leaf, &product, sid) {
        return None;
    }
    let task = entry.name.to_lowercase();
    if !task
        .strip_prefix(&product)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '.', '-', '_']))
    {
        return None;
    }
    Some((directory, product))
}

/// The finder and post-removal review use identical ownership and lock checks.
/// Re-run this before recycling, even when only a single child is selected.
pub(super) fn related_data(
    runtime: &GuiRuntime,
    name: &str,
    remaining: &[AppEntry],
    live: &StartupListing,
) -> Result<(AppEntry, JunkReport), String> {
    let scanner = runtime.junk_scanner();
    let (app, mut report) = if live.failures.is_empty() {
        scanner.scan_related_data(
            name,
            remaining,
            rbu_win32::startup::current_user_sid().as_deref(),
        )?
    } else {
        let (app, mut data) = scanner.scan_removed_data(name, remaining)?;
        data.failures.push(JunkFailure {
            label: "Startup".into(),
            message: "Some entries could not be verified. Only user app data was checked.".into(),
        });
        (app, data)
    };
    // Package ids and display names can differ from a live executable.
    // Check local PATH entries only, without resolving or launching a command.
    if let Some(paths) = std::env::var_os("PATH") {
        let file = format!("{}.exe", app.display_name);
        if std::env::split_paths(&paths).any(|dir| {
            dir.is_absolute()
                && !dir.to_string_lossy().starts_with(r"\\")
                && dir.join(&file).is_file()
        }) {
            return Err(format!(
                "{file} is still available on PATH. Its leftovers were kept."
            ));
        }
    }
    report.candidates.retain_mut(|candidate| {
        match check_folder(runtime, candidate, remaining, live) {
            Ok(()) => true,
            Err(message) => {
                report.failures.push(JunkFailure {
                    label: candidate.display.clone(),
                    message,
                });
                false
            }
        }
    });
    if live.failures.is_empty() {
        scanner.scan_registrations(
            &app,
            remaining,
            &rbu_win32::startup::Win32TaskFolders,
            &mut report,
        );
    }
    if !runtime.elevated {
        for candidate in &mut report.candidates {
            if candidate
                .registration
                .as_ref()
                .is_some_and(|r| r.machine_wide())
            {
                candidate.hard_blocked = true;
                candidate.reasons.insert(
                    0,
                    "Restart as administrator to remove this machine-wide entry.".into(),
                );
            }
        }
    }
    Ok((app, report))
}

fn check_folder(
    runtime: &GuiRuntime,
    candidate: &mut JunkCandidate,
    remaining: &[AppEntry],
    live: &StartupListing,
) -> Result<(), String> {
    let path = candidate
        .path
        .as_deref()
        .ok_or("Folder path unavailable.")?;
    if referenced(path, &live.entries) {
        return Err("Kept because a startup entry still uses this folder.".into());
    }
    let public = candidate.public_launcher;
    let shared = public
        || runtime
            .paths
            .program_data
            .as_deref()
            .is_some_and(|root| path.parent() == Some(root));
    if shared {
        if launcher_referenced(runtime, path, remaining)? {
            return Err(
                "Kept because another program, service or task refers to this folder.".into(),
            );
        }
        candidate.reasons.insert(
            0,
            if public {
                "All users share this launcher. Check other accounts before recycling it."
            } else {
                "Dedicated launcher folder in ProgramData."
            }
            .into(),
        );
    } else if candidate.is_backup_folder() {
        candidate.reasons.insert(
            0,
            "Backups can include keys and saved settings. Select separately to recycle.".into(),
        );
    }
    if !candidate.hard_blocked
        && !runtime
            .process_control
            .find_locking(path)
            .is_ok_and(|locks| locks.is_empty())
    {
        candidate.hard_blocked = true;
        candidate.reasons.insert(
            0,
            "Files may be in use. Close the app and scan again.".into(),
        );
    }
    Ok(())
}

fn launcher_referenced(
    runtime: &GuiRuntime,
    directory: &Path,
    remaining: &[AppEntry],
) -> Result<bool, String> {
    use rbu_core::{util::expand_env_vars, RegistryHive, RegistryView};
    let prefix = format!("{}\\", normalize_path_key(directory));
    let mentions = |value: &str| {
        expand_env_vars(value)
            .to_ascii_lowercase()
            .replace('/', r"\")
            .contains(&prefix)
    };
    if remaining.iter().any(|app| {
        [
            app.uninstall_string.as_deref(),
            app.quiet_uninstall_string.as_deref(),
            app.display_icon.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(mentions)
    }) {
        return Ok(true);
    }
    let root = RegistryKey::new(
        RegistryHive::Hklm,
        RegistryView::Native64,
        r"SYSTEM\CurrentControlSet\Services",
    );
    let services = runtime
        .registry
        .subkeys(&root)
        .map_err(|_| "Could not check services.")?;
    for service in services {
        let values = runtime
            .registry
            .values(&root.child(&service))
            .map_err(|_| format!("Could not check service {service}."))?;
        if values
            .iter()
            .any(|v| v.name.eq_ignore_ascii_case("ImagePath") && v.as_str().is_some_and(mentions))
        {
            return Ok(true);
        }
    }
    let tasks = rbu_win32::startup::task_references().ok_or("Could not check scheduled tasks.")?;
    Ok(tasks.iter().any(|xml| mentions(xml)))
}

pub(super) fn removed_task_folder(entry: &StartupEntry) -> Option<&str> {
    if entry.source != StartupSource::ScheduledTask {
        return None;
    }
    let (folder, task) = entry.location.strip_prefix('\\')?.split_once('\\')?;
    (!folder.is_empty() && !task.contains('\\') && task.eq_ignore_ascii_case(&entry.name))
        .then_some(folder)
}

impl Scan {
    pub(super) fn after_uninstall(apps: &[AppEntry]) -> Self {
        Self {
            products: apps
                .iter()
                .flat_map(|app| {
                    let full = app.display_name.as_str();
                    let base = rbu_core::util::versionless_app_name(full);
                    std::iter::once(full.to_owned()).chain(
                        (base.len() >= 4 && !base.eq_ignore_ascii_case(full)).then_some(base),
                    )
                })
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn removed(removed: Vec<StartupEntry>) -> Self {
        Self {
            removed,
            ..Self::default()
        }
    }
    pub(super) fn add_removed(&mut self, entries: Vec<StartupEntry>) {
        for entry in entries {
            if !self.removed.iter().any(|old| old.id == entry.id) {
                self.removed.push(entry);
            }
        }
    }
    pub(super) fn refresh(
        &mut self,
        runtime: &GuiRuntime,
        uninstalled: &[AppEntry],
        remaining: &[AppEntry],
        before: &[StartupEntry],
        report: &mut JunkReport,
    ) {
        self.sources.clear();
        self.linked.clear();
        if !uninstalled.is_empty() && !before.is_empty() {
            let owners = InstallOwnerIndex::build(uninstalled.iter().chain(remaining).map(|app| {
                (
                    app.id.clone(),
                    app.display_name.clone(),
                    app.install_location.clone(),
                )
            }));
            let belongs = |entry: &StartupEntry| {
                uninstalled
                    .iter()
                    .any(|app| matches_app(entry, app, &owners))
            };
            self.tracked = before.iter().filter(|e| belongs(e)).cloned().collect();
        }
        if self.removed.is_empty() && self.tracked.is_empty() && self.products.is_empty() {
            return;
        }
        let live = runtime.startup.list();
        if !live.failures.is_empty() {
            report.failures.push(JunkFailure {
                label: "Startup".into(),
                message:
                    "Some startup registrations could not be checked. Launcher cleanup was skipped."
                        .into(),
            });
            return;
        }
        self.linked = live
            .entries
            .iter()
            .filter(|e| orphaned(e, &self.tracked))
            .cloned()
            .collect();
        self.add_removed(
            self.tracked
                .iter()
                .filter(|e| !live.entries.iter().any(|l| l.same_registration(e)))
                .cloned()
                .collect(),
        );
        let sid = rbu_win32::startup::current_user_sid();
        let mut names = BTreeMap::new();
        let mut folders = BTreeMap::new();
        for entry in &self.removed {
            if live
                .entries
                .iter()
                .any(|other| other.same_registration(entry))
            {
                report.failures.push(JunkFailure {
                    label: entry.name.clone(),
                    message: "This startup entry is present again. Its files were kept.".into(),
                });
                continue;
            }
            if let Some(folder) = removed_task_folder(entry) {
                folders.insert(folder.to_lowercase(), (folder, &entry.name));
            }
            let helper = [
                runtime.paths.program_data.as_deref(),
                runtime.paths.public_root.as_deref(),
            ]
            .into_iter()
            .flatten()
            .find_map(|root| launcher(entry, root, sid.as_deref()));
            let name = if let Some((directory, product)) = &helper {
                if referenced(directory, &live.entries)
                    || !rbu_win32::startup::missing_launcher_target(entry).is_some_and(|p| {
                        p.file_stem()
                            .is_some_and(|s| s.eq_ignore_ascii_case(product.as_str()))
                    })
                {
                    continue;
                }
                product.clone()
            } else if let Some(path) = &entry.missing_target {
                // Only exact, absent executable names can seed user-data review.
                if entry.launch_path.is_some()
                    || entry.is_shared_host(path)
                    || !rbu_win32::startup::confirmed_missing(path)
                    || !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if stem.len() < 3
                    || !entry
                        .name
                        .to_lowercase()
                        .strip_prefix(&stem.to_lowercase())
                        .is_some_and(|rest| {
                            rest.is_empty() || rest.starts_with([' ', '.', '-', '_'])
                        })
                {
                    continue;
                }
                stem.to_owned()
            } else {
                continue;
            };
            names.insert(name.to_lowercase(), (name, Some(&entry.name)));
        }
        for name in &self.products {
            names
                .entry(name.to_lowercase())
                .or_insert_with(|| (name.clone(), None));
        }
        for (name, (folder, label)) in folders {
            if names.contains_key(&name) {
                continue;
            }
            let app = AppEntry::new(
                rbu_core::util::stable_id("removed-task-folder", &[&name]),
                folder,
                rbu_core::AppSource::Orphaned,
            );
            let mut found = JunkReport::default();
            runtime.junk_scanner().scan_task_folder(
                &app,
                remaining,
                &rbu_win32::startup::Win32TaskFolders,
                &mut found,
            );
            report.failures.extend(found.failures);
            if let Some(mut candidate) = found.candidates.pop() {
                candidate
                    .reasons
                    .insert(0, format!("From removed task {label}"));
                self.sources.push(app);
                report.candidates.push(candidate);
            }
        }
        for (name, registration) in names.into_values() {
            let (app, found) = match related_data(runtime, &name, remaining, &live) {
                Ok(data) => data,
                Err(message) => {
                    if let Some(label) = registration {
                        report.failures.push(JunkFailure {
                            label: label.clone(),
                            message,
                        });
                    }
                    continue;
                }
            };
            report.failures.extend(found.failures);
            for mut candidate in found.candidates {
                if report.candidates.iter().any(|c| {
                    c.id == candidate.id
                        || (candidate.path.is_some() && c.path == candidate.path)
                        || candidate
                            .registration
                            .as_ref()
                            .and_then(|r| r.empty_key())
                            .is_some_and(|key| {
                                c.registry_key.as_ref().is_some_and(|other| {
                                    key.hive == other.hive
                                        && key.view == other.view
                                        && key.path.eq_ignore_ascii_case(&other.path)
                                })
                            })
                }) {
                    continue;
                }
                if let Some(label) = registration {
                    candidate
                        .reasons
                        .retain(|r| r != "Folder name matches your search.");
                    candidate
                        .reasons
                        .insert(0, format!("From removed startup entry {label}"));
                }
                if !self.sources.iter().any(|a| a.id == app.id) {
                    self.sources.push(app.clone());
                }
                report.candidates.push(candidate);
            }
        }
    }

    pub(super) fn includes(&self, selected: &[JunkCandidate]) -> bool {
        selected
            .iter()
            .any(|c| self.sources.iter().any(|app| c.app_ids.contains(&app.id)))
    }
    pub(super) fn recheck(
        &self,
        runtime: &GuiRuntime,
        selected: &[JunkCandidate],
    ) -> Result<Vec<AppEntry>, String> {
        let remaining = complete_inventory(runtime.discovery.discover())?;
        let mut report = JunkReport::default();
        let mut fresh = Self::removed(self.removed.clone());
        fresh.products.clone_from(&self.products);
        fresh.refresh(runtime, &[], &remaining, &[], &mut report);
        if selected
            .iter()
            .filter(|c| self.includes(std::slice::from_ref(c)))
            .any(|c| !report.candidates.contains(c))
        {
            return Err("Leftovers or ownership changed. Scan again before cleanup.".into());
        }
        Ok(remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_folder_evidence_only_names_the_exact_parent_of_a_top_level_task() {
        let mut entry = task();
        entry.location = r"\Example\Demo Open at Login".into();
        assert_eq!(removed_task_folder(&entry), Some("Example"));
        for path in [
            r"\Demo Open at Login",
            r"\Example\Other",
            r"\Example\Nested\Demo Open at Login",
        ] {
            entry.location = path.into();
            assert_eq!(removed_task_folder(&entry), None);
        }
    }

    fn task() -> StartupEntry {
        let exe = r"C:\ProgramData\Demo-Startup-Production-S-1-5-21-1000\Demo.StartupLauncher.exe";
        let mut entry = StartupEntry::new(
            "Demo Open at Login",
            format!(r#"{exe} "C:\Program Files\WindowsApps\Demo_1_x64__vendor\Demo.exe""#),
            StartupSource::ScheduledTask,
            StartupScope::User,
            true,
            r"\Demo",
        );
        entry.launch_path = Some(exe.into());
        entry
    }

    #[test]
    fn startup_launcher_requires_own_user_direct_directory_and_matching_product() {
        let mut entry = task();
        let root = Path::new(r"C:\ProgramData");
        let sid = Some("S-1-5-21-1000");
        assert!(launcher(&entry, root, sid).is_some());
        assert!(launcher(&entry, root, None).is_none());
        assert!(launcher(&entry, root, Some("S-1-5-21-2000")).is_none());
        assert!(launcher(&entry, Path::new(r"C:\"), sid).is_none());
        entry.launch_path =
            Some(r"C:\ProgramData\SquirrelMachineInstalls\Demo.StartupLauncher.exe".into());
        assert!(launcher(&entry, root, sid).is_none());
        entry = task();
        entry.name = "Unrelated".into();
        assert!(launcher(&entry, root, sid).is_none());
    }

    #[test]
    fn startup_uninstall_names_keep_product_words_but_drop_versions() {
        let app = AppEntry::new(
            "example",
            "Example Notes v2.1 (x64)",
            rbu_core::AppSource::AppX,
        );
        let scan = Scan::after_uninstall(&[app]);
        assert_eq!(scan.products, ["Example Notes v2.1 (x64)", "example notes"]);
    }

    #[test]
    fn startup_link_requires_unchanged_previous_owner_and_missing_target() {
        let old = task();
        let tracked = std::slice::from_ref(&old);
        let owners = InstallOwnerIndex::build(std::iter::empty());
        let app = AppEntry::new("appx:Demo_1_x64__vendor", "Demo", rbu_core::AppSource::AppX);
        assert!(matches_app(&old, &app, &owners));
        let mut updated = app.clone();
        updated.id = "appx:Demo_2_x64__vendor".into();
        assert!(matches_app(&old, &updated, &owners));
        updated.id = "appx:Demo_2_x64__other".into();
        assert!(!matches_app(&old, &updated, &owners));
        assert!(!orphaned(&old, tracked));
        let mut changed = old.clone();
        changed.missing_target =
            Some(r"C:\Program Files\WindowsApps\Demo_1_x64__vendor\Demo.exe".into());
        assert!(orphaned(&changed, tracked));
        assert!(!orphaned(&changed, &[]));
        changed.command.push_str(" /new");
        assert!(!orphaned(&changed, tracked));
        changed.launch_path = Some(r"C:\Windows\System32\cmd.exe".into());
        assert!(!matches_app(&changed, &app, &owners));
    }

    #[test]
    fn startup_other_entries_protect_shared_helpers_even_when_disabled() {
        let mut entry = task();
        let folder = entry.launch_path.clone().unwrap();
        entry.enabled = false;
        entry.launch_path = None;
        entry.command = format!(r#"powershell.exe "{}""#, folder.display());
        assert!(referenced(
            folder.parent().unwrap(),
            std::slice::from_ref(&entry)
        ));
        assert!(!referenced(Path::new(r"C:\ProgramData\Demo"), &[entry]));
    }
}

//! Narrow, review-only targets. Shared registry roots never become tree candidates.
use super::{JunkCandidate, JunkFailure, JunkKind, JunkReport, JunkScanner};
use crate::model::AppEntry;
use crate::ports::{
    RegistryHive, RegistryKey, RegistryReader, RegistryValue, RegistryValueKind, RegistryView,
    RegistryWriter,
};
use crate::safety::{shared_data_name, ConfidenceLevel};
use crate::util::{app_name_variants, normalize_name_key, stable_id};

pub trait TaskFolders: Send + Sync {
    fn is_empty(&self, name: &str) -> Result<bool, String>;
    fn remove_empty(&self, name: &str) -> Result<(), String>;
}

const REGISTERED: &str = r"Software\RegisteredApplications";
const URLS: &str = r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations";
const PACKAGES: &str = r"software\classes\local settings\software\microsoft\windows\currentversion\appmodel\repository\packages\";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration(Target, String);

fn still_installed(name: &str, remaining: &[AppEntry]) -> bool {
    let product = normalize_name_key(name);
    remaining.iter().any(|app| {
        // Inventory display names can differ entirely from a Store package
        // identity. Match across versions, architectures and localized labels.
        let package = app
            .id
            .strip_prefix("appx:")
            .and_then(|s| s.split_once('_'))
            .map(|(name, _)| name.to_lowercase());
        package.is_some_and(|id| id == product || id.rsplit('.').next() == Some(&product))
            || app_name_variants(&app.display_name).contains(&product)
            || app
                .publisher
                .as_ref()
                .is_some_and(|p| normalize_name_key(p) == product)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Empty(RegistryKey),
    Stale(RegistryKey, RegistryValue),
    Folder(String),
}

fn key(hive: RegistryHive, path: impl Into<String>) -> RegistryKey {
    RegistryKey::new(hive, RegistryView::Native64, path)
}

// A user-entered name can only identify a single leaf, never a namespace.
fn specific(name: &str) -> bool {
    let lower = normalize_name_key(name);
    name.chars().filter(|c| c.is_alphanumeric()).count() >= 3
        && name.trim() == name
        && !name.ends_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._+-()".contains(c))
        && !shared_data_name(&lower)
        && !matches!(
            lower.as_str(),
            "registeredapplications"
                | "urlassociations"
                | "classes"
                | "policies"
                | "wow6432node"
                | "clients"
                | "system"
                | "default"
                | "vendors"
                | "tasks"
                | "office"
                | "mozilla"
                | "microsoftedge"
                | "update"
                | "updater"
                | "startup"
                | "applications"
                | "explorer"
        )
}

fn stale_target(value: &RegistryValue, product: &str) -> bool {
    if value.kind != RegistryValueKind::String
        || value.name.is_empty()
        || value.name.chars().any(char::is_control)
    {
        return false;
    }
    let Some(path) = value.as_str() else {
        return false;
    };
    if path.chars().any(|c| c.is_control() || "[]/:\"".contains(c))
        || path
            .split('\\')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return false;
    }
    let path = path.to_lowercase();
    let Some(base) = path.strip_suffix(r"\capabilities") else {
        return false;
    };
    if let Some(package) = base.strip_prefix(PACKAGES) {
        let Some((id, app)) = package.split_once('\\') else {
            return false;
        };
        let Some((identity, _)) = id.split_once('_') else {
            return false;
        };
        // The publisher alone is never evidence. Require the exact package
        // product and app id, allowing a generic App id for packaged apps.
        return (identity == product || identity.rsplit('.').next() == Some(product))
            && (app == product || app == "app");
    }
    base == format!(r"software\{product}")
        || matches!(base.split('\\').collect::<Vec<_>>().as_slice(),
            ["software", "clients", _, leaf] if *leaf == product)
}

impl Registration {
    pub(super) fn backup(&self) -> Option<(&RegistryKey, Option<&RegistryValue>)> {
        match &self.0 {
            Target::Empty(k) => Some((k, None)),
            Target::Stale(k, v) => Some((k, Some(v))),
            Target::Folder(_) => None,
        }
    }

    pub fn machine_wide(&self) -> bool {
        self.backup()
            .is_some_and(|(k, _)| k.hive == RegistryHive::Hklm)
    }

    pub fn empty_key(&self) -> Option<&RegistryKey> {
        if let Target::Empty(k) = &self.0 {
            Some(k)
        } else {
            None
        }
    }

    pub(super) fn matches(
        &self,
        app: &AppEntry,
        candidate: &JunkCandidate,
        remaining: &[AppEntry],
    ) -> bool {
        let expected = self.candidate(app);
        self.1 == app.display_name
            && !still_installed(&self.1, remaining)
            && candidate.kind == expected.kind
            && candidate.id == expected.id
            && candidate.display == expected.display
            && candidate.app_ids == expected.app_ids
    }

    fn candidate(&self, app: &AppEntry) -> JunkCandidate {
        let prefix = |k: &RegistryKey| {
            let hive = if k.hive == RegistryHive::Hkcu {
                "HKCU"
            } else {
                "HKLM"
            };
            format!(r"{hive}\{}", k.path)
        };
        let (kind, display, reason) = match &self.0 {
            Target::Empty(k) => (
                JunkKind::EmptyRegistryKey,
                prefix(k),
                "This key has no values or subkeys.".into(),
            ),
            Target::Stale(k, v) => (
                JunkKind::RegisteredApplication,
                format!(r"{} → {}", prefix(k), v.name),
                {
                    let version = v
                        .as_str()
                        .and_then(|path| path.split('\\').nth_back(2))
                        .and_then(|id| id.split('_').nth(1))
                        .filter(|s| {
                            !s.is_empty() && s.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
                        })
                        .map(|s| format!(" {s}"))
                        .unwrap_or_default();
                    format!(
                        "Old registration for {}{}. Its target is missing. Only this value will be removed.",
                        app.display_name, version
                    )
                },
            ),
            Target::Folder(n) => (
                JunkKind::TaskFolder,
                format!(r"Task Scheduler\{n}"),
                "No tasks or subfolders found, including hidden tasks. Removal is permanent."
                    .into(),
            ),
        };
        JunkCandidate {
            id: stable_id("junk", &[kind.tag(), &display.to_lowercase()]),
            app_ids: vec![app.id.clone()],
            kind,
            display,
            registration: Some(self.clone()),
            registry_key: None,
            path: None,
            target: None,
            size_bytes: None,
            file_count: None,
            contents: None,
            confidence: ConfidenceLevel::Questionable,
            hard_blocked: false,
            reasons: vec![reason],
            selected_by_default: false,
            requires_review: true,
            public_launcher: false,
            manual_only: false,
            reparse_point: false,
        }
    }

    pub(super) fn current(
        &self,
        reader: &dyn RegistryReader,
        tasks: Option<&dyn TaskFolders>,
    ) -> Result<bool, String> {
        let exists = |k: &RegistryKey| reader.key_exists(k).map_err(|e| e.to_string());
        match &self.0 {
            Target::Folder(name) => tasks.ok_or("Task Scheduler unavailable")?.is_empty(name),
            Target::Empty(k) => {
                if !exists(k)? {
                    return Ok(false);
                }
                if let Some(scheme) = k.path.strip_prefix(&format!("{URLS}\\")) {
                    for hive in [RegistryHive::Hkcu, RegistryHive::Hklm] {
                        if exists(&key(hive, format!(r"Software\Classes\{scheme}")))? {
                            return Ok(false);
                        }
                    }
                }
                Ok(reader.subkeys(k).map_err(|e| e.to_string())?.is_empty()
                    && reader.values(k).map_err(|e| e.to_string())?.is_empty())
            }
            Target::Stale(k, v) => {
                let path = v.as_str().ok_or("Invalid registration")?;
                for hive in [RegistryHive::Hkcu, RegistryHive::Hklm] {
                    if exists(&key(hive, path))? {
                        return Ok(false);
                    }
                }
                Ok(reader.values(k).map_err(|e| e.to_string())?.contains(v))
            }
        }
    }

    pub(super) fn remove(
        &self,
        reader: &dyn RegistryReader,
        writer: &dyn RegistryWriter,
        tasks: Option<&dyn TaskFolders>,
    ) -> Result<(), String> {
        if !self.current(reader, tasks)? {
            return Err("Registration changed. Scan again.".into());
        }
        match &self.0 {
            Target::Empty(k) => writer.delete_empty_key(k),
            Target::Stale(k, v) => writer.delete_matching_value(k, v),
            Target::Folder(name) => {
                return tasks
                    .ok_or("Task Scheduler unavailable")?
                    .remove_empty(name)
            }
        }
        .map_err(|e| e.to_string())
    }
}

impl JunkScanner {
    /// A removed task proves which folder to check, independently of its
    /// executable. This alone never authorizes registry or file discovery.
    pub fn scan_task_folder(
        &self,
        app: &AppEntry,
        remaining: &[AppEntry],
        tasks: &dyn TaskFolders,
        report: &mut JunkReport,
    ) {
        let name = &app.display_name;
        if specific(name) && !still_installed(name, remaining) {
            let registration = Registration(Target::Folder(name.clone()), name.clone());
            self.offer_registration(registration, tasks, app, report);
        }
    }

    fn offer_registration(
        &self,
        registration: Registration,
        tasks: &dyn TaskFolders,
        app: &AppEntry,
        report: &mut JunkReport,
    ) {
        match registration.current(self.registry.as_ref(), Some(tasks)) {
            Ok(true) => report.candidates.push(registration.candidate(app)),
            Ok(false) => (),
            Err(message) => report.failures.push(JunkFailure {
                label: registration.candidate(app).display,
                message,
            }),
        }
    }

    /// Only call following an ownership check for this exact removed name.
    pub fn scan_registrations(
        &self,
        app: &AppEntry,
        remaining: &[AppEntry],
        tasks: &dyn TaskFolders,
        report: &mut JunkReport,
    ) {
        let name = app.display_name.as_str();
        if !specific(name) || still_installed(name, remaining) {
            return;
        }
        let product = name.to_lowercase();
        let mut targets = vec![Target::Folder(name.into())];
        for hive in [RegistryHive::Hkcu, RegistryHive::Hklm] {
            for leaf in [name.to_owned(), format!("{name}-Production")] {
                if leaf == name || !still_installed(&leaf, remaining) {
                    targets.push(Target::Empty(key(hive, format!(r"Software\{leaf}"))));
                }
            }
            let root = key(hive, REGISTERED);
            match self.registry.values(&root) {
                Ok(values) => targets.extend(
                    values
                        .into_iter()
                        .filter(|v| stale_target(v, &product))
                        .map(|v| Target::Stale(root.clone(), v)),
                ),
                Err(e) if matches!(e.code, 2 | 3) => (),
                Err(e) => report.failures.push(JunkFailure {
                    label: REGISTERED.into(),
                    message: e.to_string(),
                }),
            }
        }
        if product
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        {
            for scheme in [product.clone(), format!("com.{product}")] {
                targets.push(Target::Empty(key(
                    RegistryHive::Hkcu,
                    format!(r"{URLS}\{scheme}"),
                )));
            }
        }
        for target in targets {
            let registration = Registration(target, name.to_owned());
            self.offer_registration(registration, tasks, app, report);
        }
    }
}

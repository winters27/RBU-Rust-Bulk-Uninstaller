//! Declarative installer quirks evaluated in priority order.
//!
//! The table owns quiet-flag synthesis, exit-code interpretation and detached
//! cleanup timing for known installer families. Keep matching pure and
//! case-insensitive with plain substring and basename checks — no regex crate.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::command::{parse_command, CommandArgument, CommandSpec, ParsedCommand};
use crate::model::{AppEntry, AppSource, InstallerType, QuietSupport};
use crate::ports::FileSystem;

const SUCCESS_CODES: &[i32] = &[0];
const REBOOT_CODES: &[i32] = &[3010, 1641];
const CANCELLED_CODES: &[i32] = &[1602, 1223];
const CHROMIUM_REBOOT_CODES: &[i32] = &[29, 3010, 1641];
const CHROMIUM_CANCELLED_CODES: &[i32] = &[21, 1602, 1223];
const CHROMIUM_VERIFY_ABSENT_CODES: &[i32] = &[19, 20];
const CHROMIUM_KNOWN_FAILURES: &[(i32, &str)] = &[(20, "UNINSTALL_FAILED")];
const MSI_VERIFY_ABSENT_CODES: &[i32] = &[1605];

/// How a matched quirk synthesizes a quiet uninstall command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuietPolicy {
    /// Leave an already recorded quiet command alone and do not synthesize.
    KeepExisting,
    /// Append only the missing flags, preserving existing arguments.
    AppendMissing(&'static [&'static str]),
    /// NSIS requires an uppercase `/S`, with `_?=` preserved unquoted last.
    NsisSilent,
    /// Windows Installer canonical `/x {GUID} /qn /norestart` form.
    Msiexec,
    /// Chromium browser setup: ensure both silent uninstall switches exist.
    Chromium,
    /// Append raw tokens verbatim (legacy InstallShield switches).
    AppendRaw(&'static [&'static str]),
    /// Launcher-managed entries stay interactive; never synthesize quiet args.
    InteractiveOnly,
}

/// Whether the uninstaller is expected to detach cleanup work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessBehavior {
    pub wait_for_spawned_children: bool,
    pub async_detach_grace: Duration,
}

/// Result of applying a quirk's exit-code policy to one process exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitDisposition {
    Success,
    Reboot,
    Cancelled,
    VerifyAbsent,
    Retryable,
}

/// Declarative exit-code classification for an installer family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitCodePolicy {
    pub success_codes: &'static [i32],
    pub reboot_codes: &'static [i32],
    pub cancelled_codes: &'static [i32],
    /// Non-zero codes that count as success only when removal is verified.
    pub verify_absent_codes: &'static [i32],
    /// Any otherwise-unclassified non-zero code requires verified removal.
    pub verify_absent_on_nonzero: bool,
    /// Known failure codes with a short installer-specific diagnostic.
    pub known_failures: &'static [(i32, &'static str)],
}

impl ExitCodePolicy {
    pub fn classify(&self, code: i32) -> ExitDisposition {
        if self.success_codes.contains(&code) {
            ExitDisposition::Success
        } else if self.reboot_codes.contains(&code) {
            ExitDisposition::Reboot
        } else if self.cancelled_codes.contains(&code) {
            ExitDisposition::Cancelled
        } else if self.verify_absent_codes.contains(&code)
            || (self.verify_absent_on_nonzero && code != 0)
        {
            ExitDisposition::VerifyAbsent
        } else {
            ExitDisposition::Retryable
        }
    }

    pub fn expects_verified_absence(&self, code: i32) -> bool {
        self.verify_absent_codes.contains(&code) || self.verify_absent_on_nonzero
    }
}

const DEFAULT_PROCESS_BEHAVIOR: ProcessBehavior = ProcessBehavior {
    wait_for_spawned_children: false,
    async_detach_grace: Duration::ZERO,
};

/// Policy used when no quirk matches. It preserves RBU's historical behavior:
/// standard Windows Installer success/reboot codes plus verified-absence
/// fallback for other non-zero exits.
pub const DEFAULT_EXIT_CODE_POLICY: ExitCodePolicy = ExitCodePolicy {
    success_codes: SUCCESS_CODES,
    reboot_codes: REBOOT_CODES,
    cancelled_codes: CANCELLED_CODES,
    verify_absent_codes: &[],
    verify_absent_on_nonzero: true,
    known_failures: &[],
};

/// One row in the declarative installer-quirks table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallerQuirkRule {
    pub id: &'static str,
    pub label: &'static str,
    /// Optional source match (e.g. launcher-managed games).
    pub sources: Option<&'static [AppSource]>,
    /// Optional already-classified installer type match.
    pub installer_kinds: Option<&'static [InstallerType]>,
    /// Optional uninstaller executable basename match (case-insensitive).
    pub exe_names: Option<&'static [&'static str]>,
    /// Optional case-insensitive substring match against uninstall strings.
    pub command_contains: Option<&'static [&'static str]>,
    /// Optional targeted display-name or publisher substring match.
    pub name_or_publisher_contains: Option<&'static [&'static str]>,
    pub quiet_policy: QuietPolicy,
    pub quiet_support: QuietSupport,
    pub exit_code_policy: ExitCodePolicy,
    pub process_behavior: ProcessBehavior,
    pub user_note: Option<&'static str>,
}

impl InstallerQuirkRule {
    /// Pure, case-insensitive predicate check. Every provided predicate must
    /// match; entries within a slice are alternatives.
    pub fn matches(&self, app: &AppEntry) -> bool {
        if let Some(sources) = self.sources {
            if !sources.contains(&app.source) {
                return false;
            }
        }
        if let Some(kinds) = self.installer_kinds {
            let kind = infer_installer_type(app);
            if !kinds.contains(&kind) {
                return false;
            }
        }
        if let Some(exe_names) = self.exe_names {
            let names = uninstaller_exe_names(app);
            if !exe_names
                .iter()
                .any(|wanted| names.iter().any(|name| name.eq_ignore_ascii_case(wanted)))
            {
                return false;
            }
        }
        if let Some(needles) = self.command_contains {
            let haystack = command_search_text(app);
            if !needles
                .iter()
                .any(|needle| haystack.contains(&needle.to_ascii_lowercase()))
            {
                return false;
            }
        }
        if let Some(needles) = self.name_or_publisher_contains {
            let haystack = name_or_publisher_text(app);
            if !needles
                .iter()
                .any(|needle| haystack.contains(&needle.to_ascii_lowercase()))
            {
                return false;
            }
        }
        true
    }

    /// Synthesize a silent uninstall command without clobbering existing args.
    pub fn synthesize_quiet(&self, parsed: &ParsedCommand) -> Option<String> {
        match self.quiet_policy {
            QuietPolicy::KeepExisting | QuietPolicy::InteractiveOnly => None,
            QuietPolicy::AppendMissing(flags) => append_missing_arguments(parsed, flags),
            QuietPolicy::NsisSilent => synthesize_nsis(parsed),
            QuietPolicy::Msiexec => synthesize_msi(parsed),
            QuietPolicy::Chromium => synthesize_chromium(parsed),
            QuietPolicy::AppendRaw(flags) => append_raw_missing_arguments(parsed, flags),
        }
    }

    pub fn info(&self) -> QuirkInfo {
        QuirkInfo {
            id: self.id.to_string(),
            label: self.label.to_string(),
            user_note: self.user_note.map(str::to_owned),
        }
    }
}

/// Serialized quirk metadata shown by the CLI dry-run inspector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuirkInfo {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_note: Option<String>,
}

/// The single declarative table. Order is priority: more specific first.
pub const QUIRK_RULES: &[InstallerQuirkRule] = &[
    InstallerQuirkRule {
        id: "launcher-game",
        label: "Launcher-managed",
        sources: Some(&[
            AppSource::Steam,
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
        ]),
        installer_kinds: None,
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::InteractiveOnly,
        quiet_support: QuietSupport::Unsupported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: &[],
            verify_absent_on_nonzero: false,
            known_failures: &[],
        },
        process_behavior: DEFAULT_PROCESS_BEHAVIOR,
        user_note: Some(
            "Launcher-managed game: uninstalls via its game launcher and typically requires interactive confirmation",
        ),
    },
    InstallerQuirkRule {
        id: "chromium",
        label: "Chromium",
        sources: None,
        installer_kinds: None,
        exe_names: Some(&["setup.exe"]),
        command_contains: Some(&[
            "--uninstall",
            "--force-uninstall",
            "chrome",
            "chromium",
            "msedge",
            "microsoft\\edge",
            "brave",
            "vivaldi",
            "opera",
        ]),
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::Chromium,
        quiet_support: QuietSupport::Supported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: CHROMIUM_REBOOT_CODES,
            cancelled_codes: CHROMIUM_CANCELLED_CODES,
            verify_absent_codes: CHROMIUM_VERIFY_ABSENT_CODES,
            verify_absent_on_nonzero: true,
            known_failures: CHROMIUM_KNOWN_FAILURES,
        },
        process_behavior: ProcessBehavior {
            wait_for_spawned_children: true,
            async_detach_grace: Duration::from_millis(2000),
        },
        user_note: Some(
            "Chromium installer: verifies removal after exit because setup.exe may return non-zero codes on success",
        ),
    },
    InstallerQuirkRule {
        id: "squirrel-electron",
        label: "Squirrel / Electron",
        sources: None,
        installer_kinds: Some(&[InstallerType::Squirrel]),
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::AppendMissing(&["--uninstall", "-s"]),
        quiet_support: QuietSupport::Supported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: &[],
            verify_absent_on_nonzero: true,
            known_failures: &[],
        },
        process_behavior: ProcessBehavior {
            wait_for_spawned_children: true,
            async_detach_grace: Duration::from_millis(2000),
        },
        user_note: Some(
            "Squirrel / Electron updater: Update.exe may hand cleanup to a child process; RBU waits briefly and verifies removal after non-zero exits",
        ),
    },
    InstallerQuirkRule {
        id: "inno-setup",
        label: "Inno Setup",
        sources: None,
        installer_kinds: Some(&[InstallerType::InnoSetup]),
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::AppendMissing(&[
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/SP-",
        ]),
        quiet_support: QuietSupport::Supported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: &[],
            verify_absent_on_nonzero: true,
            known_failures: &[],
        },
        process_behavior: DEFAULT_PROCESS_BEHAVIOR,
        user_note: Some(
            "Inno Setup uninstaller: appends missing /VERYSILENT /SUPPRESSMSGBOXES /NORESTART switches; reboot exit codes are reported, not automatic",
        ),
    },
    InstallerQuirkRule {
        id: "nsis",
        label: "NSIS",
        sources: None,
        installer_kinds: Some(&[InstallerType::Nsis]),
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::NsisSilent,
        quiet_support: QuietSupport::Supported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: &[],
            verify_absent_on_nonzero: true,
            known_failures: &[],
        },
        process_behavior: ProcessBehavior {
            wait_for_spawned_children: true,
            async_detach_grace: Duration::ZERO,
        },
        user_note: Some(
            "NSIS uninstaller: /S is case-sensitive; a trailing unquoted _?= argument is preserved last",
        ),
    },
    InstallerQuirkRule {
        id: "msi-wix",
        label: "MSI / WiX",
        sources: None,
        installer_kinds: Some(&[InstallerType::Msi]),
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::Msiexec,
        quiet_support: QuietSupport::Supported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: MSI_VERIFY_ABSENT_CODES,
            verify_absent_on_nonzero: true,
            known_failures: &[],
        },
        process_behavior: DEFAULT_PROCESS_BEHAVIOR,
        user_note: Some(
            "Windows Installer: /qn /norestart is synthesized; exit 1605 is accepted only when the product registration is verified gone",
        ),
    },
    InstallerQuirkRule {
        id: "wix-burn",
        label: "WiX Burn",
        sources: None,
        installer_kinds: Some(&[InstallerType::Burn]),
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::AppendMissing(&["/uninstall", "/quiet", "/norestart"]),
        quiet_support: QuietSupport::Supported,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: &[],
            verify_absent_on_nonzero: true,
            known_failures: &[],
        },
        process_behavior: DEFAULT_PROCESS_BEHAVIOR,
        user_note: Some("WiX Burn bundle: uses /uninstall /quiet /norestart"),
    },
    InstallerQuirkRule {
        id: "installshield",
        label: "InstallShield",
        sources: None,
        installer_kinds: Some(&[InstallerType::InstallShield]),
        exe_names: None,
        command_contains: None,
        name_or_publisher_contains: None,
        quiet_policy: QuietPolicy::AppendRaw(&["/s", "/v\"/qn /norestart\""]),
        quiet_support: QuietSupport::Uncertain,
        exit_code_policy: ExitCodePolicy {
            success_codes: SUCCESS_CODES,
            reboot_codes: REBOOT_CODES,
            cancelled_codes: CANCELLED_CODES,
            verify_absent_codes: &[],
            verify_absent_on_nonzero: true,
            known_failures: &[],
        },
        process_behavior: DEFAULT_PROCESS_BEHAVIOR,
        user_note: Some(
            "InstallShield installer: legacy silent switches are uncertain and may require an interactive response file",
        ),
    },
];

/// Alias for callers that prefer the descriptive table name.
pub const INSTALLER_QUIRKS: &[InstallerQuirkRule] = QUIRK_RULES;

fn quirk_excluded(app: &AppEntry) -> bool {
    matches!(
        app.source,
        AppSource::AppX
            | AppSource::Winget
            | AppSource::Scoop
            | AppSource::Chocolatey
            | AppSource::WindowsFeature
            | AppSource::WindowsUpdate
    ) || matches!(
        app.installer_type,
        InstallerType::AppX
            | InstallerType::Winget
            | InstallerType::Scoop
            | InstallerType::Chocolatey
            | InstallerType::Portable
    )
}

/// Resolve the highest-priority matching quirk for an app.
///
/// Dedicated handlers (Store/AppX, Windows servicing and package managers)
/// are excluded so quirks never mutate their commands.
pub fn resolve_quirk(app: &AppEntry) -> Option<&'static InstallerQuirkRule> {
    if quirk_excluded(app) {
        return None;
    }
    QUIRK_RULES.iter().find(|rule| rule.matches(app))
}

/// Classify an exit code through the matched quirk, falling back to defaults.
pub fn classify_exit(quirk: Option<&InstallerQuirkRule>, code: i32) -> ExitDisposition {
    quirk.map_or_else(
        || DEFAULT_EXIT_CODE_POLICY.classify(code),
        |rule| rule.exit_code_policy.classify(code),
    )
}

/// Diagnostic for a non-zero exit that did not verify removal.
pub fn failure_message(quirk: Option<&InstallerQuirkRule>, code: i32) -> String {
    let Some(rule) = quirk else {
        return format!("uninstaller exited with code {code}");
    };
    if let Some((_, detail)) = rule
        .exit_code_policy
        .known_failures
        .iter()
        .find(|(known, _)| *known == code)
    {
        return format!(
            "{} uninstaller failed: {detail} ({code}); the app is still installed",
            rule.label
        );
    }
    if rule.exit_code_policy.expects_verified_absence(code) {
        format!(
            "{} uninstaller exited with code {code}; the app is still installed",
            rule.label
        )
    } else {
        format!("uninstaller exited with code {code}")
    }
}

/// Choose the recorded base command for quiet mode before user override tokens.
///
/// If a recorded quiet command exactly matches the quirk's synthesized default
/// and the user configured explicit quiet flags, those user flags win by
/// falling back to the normal uninstall command (then appending the override).
/// A distinct recorded `QuietUninstallString` is never overwritten.
pub fn quiet_command_base<'a>(
    app: &'a AppEntry,
    fs: &dyn FileSystem,
    user_override: &[String],
) -> Option<&'a str> {
    let quiet = app
        .quiet_uninstall_string
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    let normal = app
        .uninstall_string
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    let Some(quiet) = quiet else {
        return normal;
    };
    if !user_override.is_empty() {
        if let (Some(normal), Some(quirk)) = (normal, resolve_quirk(app)) {
            let parsed = parse_command(normal, fs);
            if quirk.synthesize_quiet(&parsed).as_deref() == Some(quiet) {
                return Some(normal);
            }
        }
    }
    Some(quiet)
}

/// Infer a concrete installer type from metadata and strings without touching
/// the filesystem. This mirrors the heuristics classifier minus PE markers.
pub fn infer_installer_type(app: &AppEntry) -> InstallerType {
    infer_installer_type_with_markers(app, &[])
}

pub(crate) fn infer_installer_type_with_markers(app: &AppEntry, markers: &[&str]) -> InstallerType {
    if app.installer_type != InstallerType::Unknown {
        return app.installer_type;
    }
    if let Some(kind) = source_installer_type(app.source) {
        return kind;
    }
    if app.source.is_windows_component() {
        return InstallerType::Unknown;
    }

    let lower = command_search_text(app);
    let exe_names = uninstaller_exe_names(app);
    let has_exe_name = |wanted: &str| exe_names.iter().any(|name| name == wanted);

    if has_msi_text(&lower) {
        return InstallerType::Msi;
    }
    if app
        .registry_key
        .as_ref()
        .is_some_and(|key| key.path.to_ascii_lowercase().ends_with("_is1"))
        || exe_names.iter().any(|name| is_inno_uninstaller_name(name))
        || markers.contains(&"Inno Setup")
    {
        return InstallerType::InnoSetup;
    }
    if has_exe_name("uninstall.exe")
        || has_exe_name("uninst.exe")
        || lower.contains("nsis")
        || lower.contains("nullsoftinst")
        || markers.contains(&"NullsoftInst")
    {
        return InstallerType::Nsis;
    }
    if (has_exe_name("update.exe") && lower.contains("--uninstall"))
        || lower.contains("squirrel")
        || lower.contains("velopack")
        || markers.contains(&"Squirrel")
        || markers.contains(&"Velopack")
    {
        return InstallerType::Squirrel;
    }
    let publisher = app.publisher.as_deref().unwrap_or("").to_ascii_lowercase();
    if publisher.contains("installshield")
        || lower.contains("installshield")
        || markers.contains(&"InstallShield")
        || markers.contains(&"ISSetup")
    {
        return InstallerType::InstallShield;
    }
    if markers.contains(&"WixBundle") || markers.contains(&"Burn") {
        return InstallerType::Burn;
    }
    InstallerType::Unknown
}

pub(crate) fn source_installer_type(source: AppSource) -> Option<InstallerType> {
    match source {
        AppSource::AppX => Some(InstallerType::AppX),
        AppSource::Steam => Some(InstallerType::Steam),
        AppSource::Scoop => Some(InstallerType::Scoop),
        AppSource::Chocolatey => Some(InstallerType::Chocolatey),
        AppSource::Winget => Some(InstallerType::Winget),
        AppSource::Msi => Some(InstallerType::Msi),
        AppSource::Epic
        | AppSource::Gog
        | AppSource::Ea
        | AppSource::Ubisoft
        | AppSource::WindowsFeature
        | AppSource::WindowsUpdate
        | AppSource::Registry
        | AppSource::Orphaned => None,
    }
}

fn command_search_text(app: &AppEntry) -> String {
    [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::to_ascii_lowercase)
    .collect::<Vec<_>>()
    .join(" ")
}

fn name_or_publisher_text(app: &AppEntry) -> String {
    format!(
        "{} {}",
        app.display_name.to_ascii_lowercase(),
        app.publisher.as_deref().unwrap_or("").to_ascii_lowercase()
    )
}

fn uninstaller_exe_names(app: &AppEntry) -> Vec<String> {
    let mut names = Vec::new();
    for raw in [
        app.uninstall_string.as_deref(),
        app.quiet_uninstall_string.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        let Some(name) = command_exe_name(raw) else {
            continue;
        };
        if !names.iter().any(|existing| existing == &name) {
            names.push(name);
        }
    }
    names
}

fn command_exe_name(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search = 0;
    while let Some(offset) = lower[search..].find(".exe") {
        let end = search + offset + 4;
        let boundary_ok = bytes
            .get(end)
            .is_none_or(|byte| matches!(byte, b' ' | b'\t' | b'"' | b'\r' | b'\n'));
        if boundary_ok {
            let head = &lower[..end];
            let start = head
                .rfind(['\\', '/', '"'])
                .map_or(0, |separator| separator + 1);
            let name = head[start..].trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
        search = end;
    }
    None
}

fn has_msi_text(text: &str) -> bool {
    text.contains("msiexec") || text.contains("windowsinstaller") || contains_msi_guid(text)
}

pub(crate) fn contains_msi_guid(text: &str) -> bool {
    extract_guid(text).is_some()
}

pub(crate) fn extract_guid(text: &str) -> Option<String> {
    let mut index = 0;
    while let Some(offset) = text[index..].find('{') {
        let start = index + offset;
        let Some(end) = text[start..].find('}') else {
            break;
        };
        let candidate = &text[start..=start + end];
        let inner = &candidate[1..candidate.len() - 1];
        if inner.len() == 36
            && inner
                .chars()
                .all(|character| character.is_ascii_hexdigit() || character == '-')
        {
            return Some(candidate.to_string());
        }
        index = start + end + 1;
    }
    None
}

fn is_inno_uninstaller_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("unins") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(".exe") else {
        return false;
    };
    !digits.is_empty() && digits.chars().all(|character| character.is_ascii_digit())
}

fn append_missing_arguments(parsed: &ParsedCommand, arguments: &[&str]) -> Option<String> {
    let mut spec = CommandSpec::from_parsed(parsed);
    for argument in arguments {
        if !spec
            .arguments
            .iter()
            .any(|existing| existing.as_str().eq_ignore_ascii_case(argument))
        {
            spec.arguments
                .push(CommandArgument::Quoted((*argument).to_string()));
        }
    }
    Some(spec.command_line())
}

fn append_raw_missing_arguments(parsed: &ParsedCommand, arguments: &[&str]) -> Option<String> {
    let mut spec = CommandSpec::from_parsed(parsed);
    for argument in arguments {
        if !spec
            .arguments
            .iter()
            .any(|existing| existing.as_str().eq_ignore_ascii_case(argument))
        {
            spec.arguments
                .push(CommandArgument::Raw((*argument).to_string()));
        }
    }
    Some(spec.command_line())
}

fn synthesize_nsis(parsed: &ParsedCommand) -> Option<String> {
    let mut spec = CommandSpec::from_parsed(parsed);
    // Keep any `_?=` token unquoted and last. NSIS is case-sensitive about the
    // uppercase `/S` switch, so a lowercase `/s` does not satisfy it.
    let trailing = spec
        .arguments
        .iter()
        .rposition(|argument| argument.as_str().starts_with("_?="))
        .map(|index| spec.arguments.remove(index))
        .map(|argument| argument.as_str().to_string());
    if !spec
        .arguments
        .iter()
        .any(|argument| argument.as_str() == "/S")
    {
        spec.arguments
            .push(CommandArgument::Quoted("/S".to_string()));
    }
    if let Some(raw) = trailing {
        spec.arguments.push(CommandArgument::Raw(raw));
    }
    Some(spec.command_line())
}

fn synthesize_msi(parsed: &ParsedCommand) -> Option<String> {
    if let Some(code) = extract_guid(&parsed.arguments.join(" ")) {
        return Some(format!("msiexec.exe /x {code} /qn /norestart"));
    }
    append_missing_arguments(parsed, &["/qn", "/norestart"])
}

fn synthesize_chromium(parsed: &ParsedCommand) -> Option<String> {
    let mut spec = CommandSpec::from_parsed(parsed);
    for flag in ["--uninstall", "--force-uninstall"] {
        if !spec
            .arguments
            .iter()
            .any(|argument| argument.as_str().eq_ignore_ascii_case(flag))
        {
            spec.arguments
                .push(CommandArgument::Quoted(flag.to_string()));
        }
    }
    Some(spec.command_line())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn parsed(program: &str, arguments: &[&str]) -> ParsedCommand {
        ParsedCommand {
            program: PathBuf::from(program),
            arguments: arguments.iter().map(|value| (*value).to_string()).collect(),
            program_exists: true,
        }
    }

    fn app(name: &str, source: AppSource, uninstall: &str) -> AppEntry {
        let mut entry = AppEntry::new("test", name, source);
        entry.uninstall_string = Some(uninstall.to_string());
        entry
    }

    fn resolved(app: &AppEntry) -> &'static InstallerQuirkRule {
        resolve_quirk(app).expect("expected a matched quirk")
    }

    #[test]
    fn table_covers_required_families() {
        for id in [
            "chromium",
            "squirrel-electron",
            "inno-setup",
            "nsis",
            "msi-wix",
            "launcher-game",
        ] {
            assert!(
                QUIRK_RULES.iter().any(|rule| rule.id == id),
                "missing quirk family {id}"
            );
        }
        assert_eq!(INSTALLER_QUIRKS.len(), QUIRK_RULES.len());
    }

    #[test]
    fn matches_chromium_from_setup_exe_and_flags_or_browser_tokens() {
        for (name, command) in [
            (
                "Chrome",
                r#""C:\Program Files\Google\Chrome\Application\1\Installer\setup.exe" --uninstall --channel=stable"#,
            ),
            (
                "Microsoft Edge",
                r#"C:\Program Files (x86)\Microsoft\Edge\Application\1\Installer\setup.exe --uninstall --msedge"#,
            ),
            (
                "Brave",
                r#""C:\Program Files\BraveSoftware\Brave-Browser\Application\1\Installer\setup.exe" --uninstall --brave"#,
            ),
            (
                "Vivaldi",
                r#""C:\Program Files\Vivaldi\Application\1\Installer\setup.exe" --uninstall --vivaldi"#,
            ),
            (
                "Opera",
                r#""C:\Program Files\Opera\1\Installer\setup.exe" --uninstall --opera"#,
            ),
            (
                "WebView",
                r#""C:\Program Files (x86)\Microsoft\EdgeWebView\Application\1\Installer\setup.exe" --uninstall"#,
            ),
        ] {
            let entry = app(name, AppSource::Registry, command);
            assert_eq!(resolved(&entry).id, "chromium", "{name}");
        }

        let generic_setup = app("Demo", AppSource::Registry, r#"C:\Demo\setup.exe /repair"#);
        assert!(resolve_quirk(&generic_setup).is_none());
    }

    #[test]
    fn matches_all_installer_families_without_regex_or_case_sensitivity() {
        let squirrel = app(
            "Discord",
            AppSource::Registry,
            r#""C:\Users\me\AppData\Local\Discord\Update.exe" --uninstall"#,
        );
        assert_eq!(resolved(&squirrel).id, "squirrel-electron");

        let inno = app(
            "Demo",
            AppSource::Registry,
            r#""C:\Program Files\Demo\UNINS000.EXE" /SILENT"#,
        );
        assert_eq!(resolved(&inno).id, "inno-setup");

        let nsis = app(
            "Demo",
            AppSource::Registry,
            r#""C:\Program Files\Demo\Uninstall.exe""#,
        );
        assert_eq!(resolved(&nsis).id, "nsis");

        let msi = app(
            "Demo",
            AppSource::Registry,
            r#"MsiExec.exe /I{11111111-2222-3333-4444-555555555555}"#,
        );
        assert_eq!(resolved(&msi).id, "msi-wix");

        let burn = app("Demo", AppSource::Registry, r#"C:\Demo\bundle.exe"#);
        assert_eq!(
            infer_installer_type_with_markers(&burn, &["WixBundle"]),
            InstallerType::Burn
        );
        let mut burn_marked = burn.clone();
        burn_marked.installer_type = InstallerType::Burn;
        assert_eq!(resolved(&burn_marked).id, "wix-burn");
    }

    #[test]
    fn launcher_sources_win_priority_over_generic_installer_kinds() {
        for source in [
            AppSource::Steam,
            AppSource::Epic,
            AppSource::Gog,
            AppSource::Ea,
            AppSource::Ubisoft,
        ] {
            let mut entry = app("Game", source, r#""C:\Games\Game\unins000.exe" /SILENT"#);
            entry.installer_type = InstallerType::InnoSetup;
            let quirk = resolved(&entry);
            assert_eq!(quirk.id, "launcher-game", "{source:?}");
            assert_eq!(quirk.quiet_policy, QuietPolicy::InteractiveOnly);
            assert_eq!(quirk.quiet_support, QuietSupport::Unsupported);
            assert!(quirk.user_note.unwrap_or("").contains("game launcher"));
        }
    }

    #[test]
    fn specific_rules_precede_generic_installer_families() {
        let steam_chromium_like = app(
            "Game",
            AppSource::Steam,
            r#""C:\Games\setup.exe" --uninstall"#,
        );
        assert_eq!(resolved(&steam_chromium_like).id, "launcher-game");

        let chromium_in_squirrel_named_dir = app(
            "Browser",
            AppSource::Registry,
            r#""C:\Squirrel\setup.exe" --uninstall"#,
        );
        assert_eq!(resolved(&chromium_in_squirrel_named_dir).id, "chromium");

        let nsis_command = app(
            "Setup",
            AppSource::Registry,
            r#""C:\Demo\setup.exe" /S --nsis-mode"#,
        );
        assert_eq!(resolved(&nsis_command).id, "nsis");
    }

    #[test]
    fn dedicated_handlers_are_never_matched_by_quirks() {
        for source in [
            AppSource::WindowsFeature,
            AppSource::WindowsUpdate,
            AppSource::AppX,
            AppSource::Winget,
            AppSource::Scoop,
            AppSource::Chocolatey,
        ] {
            let mut entry = app(
                "Managed",
                source,
                "MsiExec.exe /I{11111111-2222-3333-4444-555555555555}",
            );
            assert!(resolve_quirk(&entry).is_none(), "{source:?}");
            entry.installer_type = InstallerType::Msi;
            assert!(resolve_quirk(&entry).is_none(), "{source:?} classified");
        }
    }

    #[test]
    fn name_or_publisher_predicate_and_case_insensitive_matching() {
        let rule = InstallerQuirkRule {
            id: "demo",
            label: "Demo",
            sources: None,
            installer_kinds: None,
            exe_names: None,
            command_contains: None,
            name_or_publisher_contains: Some(&["Tricky Suite"]),
            quiet_policy: QuietPolicy::KeepExisting,
            quiet_support: QuietSupport::Supported,
            exit_code_policy: DEFAULT_EXIT_CODE_POLICY,
            process_behavior: DEFAULT_PROCESS_BEHAVIOR,
            user_note: None,
        };
        let mut entry = app("tricky suite", AppSource::Registry, "unins000.exe");
        entry.publisher = Some("ACME".into());
        assert!(rule.matches(&entry));
        entry.display_name = "Other".into();
        entry.publisher = Some("tricky suite publisher".into());
        assert!(rule.matches(&entry));
        entry.publisher = None;
        assert!(!rule.matches(&entry));
    }

    #[test]
    fn chromium_quiet_synthesis_adds_both_flags_without_clobbering() {
        let rule = resolved(&app(
            "Chrome",
            AppSource::Registry,
            r#""C:\Chrome\setup.exe" --uninstall --channel=stable"#,
        ));
        let once = rule
            .synthesize_quiet(&parsed(
                r"C:\Chrome\setup.exe",
                &["--uninstall", "--channel=stable"],
            ))
            .unwrap();
        assert_eq!(
            once,
            r"C:\Chrome\setup.exe --uninstall --channel=stable --force-uninstall"
        );
        let twice = rule
            .synthesize_quiet(&parsed(
                r"C:\Chrome\setup.exe",
                &["--uninstall", "--channel=stable", "--force-uninstall"],
            ))
            .unwrap();
        assert_eq!(twice, once);
    }

    #[test]
    fn inno_quiet_synthesis_is_idempotent_and_avoids_duplicate_flags() {
        let rule = resolved(&app(
            "Demo",
            AppSource::Registry,
            r#""C:\Demo\unins000.exe""#,
        ));
        let once = rule
            .synthesize_quiet(&parsed(r"C:\Demo\unins000.exe", &[]))
            .unwrap();
        assert!(once.contains("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-"));
        let twice = rule
            .synthesize_quiet(&parsed(
                r"C:\Demo\unins000.exe",
                &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"],
            ))
            .unwrap();
        assert_eq!(twice, once);

        let existing = rule
            .synthesize_quiet(&parsed(
                r"C:\Demo\unins000.exe",
                &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"],
            ))
            .unwrap();
        assert_eq!(existing.matches("/VERYSILENT").count(), 1);
        assert!(existing.ends_with("/SP-"));
    }

    #[test]
    fn nsis_quiet_synthesis_keeps_uppercase_s_and_raw_suffix_last() {
        let rule = resolved(&app(
            "Demo",
            AppSource::Registry,
            r#""C:\Demo\uninstall.exe" _?=C:\Program Files\Demo"#,
        ));
        let once = rule
            .synthesize_quiet(&parsed(
                r"C:\Demo\uninstall.exe",
                &["_?=C:\\Program Files\\Demo"],
            ))
            .unwrap();
        assert_eq!(once, r"C:\Demo\uninstall.exe /S _?=C:\Program Files\Demo");
        let twice = rule
            .synthesize_quiet(&parsed(
                r"C:\Demo\uninstall.exe",
                &["/S", "_?=C:\\Program Files\\Demo"],
            ))
            .unwrap();
        assert_eq!(twice, once);

        let lowercase = rule
            .synthesize_quiet(&parsed(r"C:\Demo\uninstall.exe", &["/s"]))
            .unwrap();
        assert!(lowercase.contains("/s /S"), "{lowercase}");
        let upper = rule
            .synthesize_quiet(&parsed(r"C:\Demo\uninstall.exe", &["/S"]))
            .unwrap();
        assert_eq!(upper.matches("/S").count(), 1);
    }

    #[test]
    fn squirrel_quiet_synthesis_adds_uninstall_and_s_only_when_missing() {
        let rule = resolved(&app(
            "Discord",
            AppSource::Registry,
            r#""C:\Users\me\AppData\Local\Discord\Update.exe" --uninstall"#,
        ));
        let once = rule
            .synthesize_quiet(&parsed(
                r"C:\Users\me\AppData\Local\Discord\Update.exe",
                &["--uninstall"],
            ))
            .unwrap();
        assert!(once.ends_with("--uninstall -s"), "{once}");
        let twice = rule
            .synthesize_quiet(&parsed(
                r"C:\Users\me\AppData\Local\Discord\Update.exe",
                &["--uninstall", "-s"],
            ))
            .unwrap();
        assert_eq!(twice, once);
        assert_eq!(twice.matches("--uninstall").count(), 1);
        assert_eq!(twice.matches("-s").count(), 1);
    }

    #[test]
    fn msi_quiet_synthesis_canonicalizes_and_is_idempotent() {
        let rule = resolved(&app(
            "Demo",
            AppSource::Registry,
            r"msiexec.exe /I{11111111-2222-3333-4444-555555555555}",
        ));
        let once = rule
            .synthesize_quiet(&parsed(
                "msiexec.exe",
                &["/I{11111111-2222-3333-4444-555555555555}"],
            ))
            .unwrap();
        assert_eq!(
            once,
            "msiexec.exe /x {11111111-2222-3333-4444-555555555555} /qn /norestart"
        );
        let twice = rule
            .synthesize_quiet(&parsed(
                "msiexec.exe",
                &[
                    "/x",
                    "{11111111-2222-3333-4444-555555555555}",
                    "/qn",
                    "/norestart",
                ],
            ))
            .unwrap();
        assert_eq!(twice, once);

        let no_guid = rule
            .synthesize_quiet(&parsed("setup.exe", &["/qn"]))
            .unwrap();
        assert_eq!(no_guid, "setup.exe /qn /norestart");
    }

    #[test]
    fn burn_and_installshield_synthesis_preserve_expected_flags() {
        let mut burn_app = app("Bundle", AppSource::Registry, r"C:\Demo\bundle.exe");
        burn_app.installer_type = InstallerType::Burn;
        let burn = resolved(&burn_app);
        assert_eq!(burn.id, "wix-burn");
        let burn_quiet = burn
            .synthesize_quiet(&parsed(r"C:\Demo\bundle.exe", &["/quiet"]))
            .unwrap();
        assert_eq!(
            burn_quiet,
            r"C:\Demo\bundle.exe /quiet /uninstall /norestart"
        );
        let burn_again = burn
            .synthesize_quiet(&parsed(
                r"C:\Demo\bundle.exe",
                &["/quiet", "/uninstall", "/norestart"],
            ))
            .unwrap();
        assert_eq!(burn_again, burn_quiet);

        let mut shield_app = app("Demo", AppSource::Registry, r"C:\Demo\setup.exe");
        shield_app.installer_type = InstallerType::InstallShield;
        let shield = resolved(&shield_app);
        assert_eq!(shield.id, "installshield");
        assert_eq!(shield.quiet_support, QuietSupport::Uncertain);
        let quiet = shield
            .synthesize_quiet(&parsed(r"C:\Demo\setup.exe", &[]))
            .unwrap();
        assert_eq!(quiet, r#"C:\Demo\setup.exe /s /v"/qn /norestart""#);
    }

    #[test]
    fn exit_code_policy_classifies_reboot_verify_absent_and_chromium_codes() {
        let chrome = resolved(&app(
            "Chrome",
            AppSource::Registry,
            r#"C:\Chrome\setup.exe --uninstall"#,
        ));
        assert_eq!(classify_exit(Some(chrome), 0), ExitDisposition::Success);
        assert_eq!(classify_exit(Some(chrome), 3010), ExitDisposition::Reboot);
        assert_eq!(classify_exit(Some(chrome), 1641), ExitDisposition::Reboot);
        assert_eq!(classify_exit(Some(chrome), 29), ExitDisposition::Reboot);
        assert_eq!(classify_exit(Some(chrome), 21), ExitDisposition::Cancelled);
        assert_eq!(
            classify_exit(Some(chrome), 19),
            ExitDisposition::VerifyAbsent
        );
        assert_eq!(
            classify_exit(Some(chrome), 20),
            ExitDisposition::VerifyAbsent
        );
        assert_eq!(
            classify_exit(Some(chrome), 5),
            ExitDisposition::VerifyAbsent
        );
        let failure = failure_message(Some(chrome), 20);
        assert!(failure.contains("UNINSTALL_FAILED (20)"), "{failure}");
        assert!(failure.contains("still installed"), "{failure}");

        let inno = resolved(&app("Demo", AppSource::Registry, r#"C:\Demo\unins000.exe"#));
        assert_eq!(classify_exit(Some(inno), 3010), ExitDisposition::Reboot);
        assert_eq!(classify_exit(Some(inno), 1641), ExitDisposition::Reboot);
        assert_eq!(classify_exit(Some(inno), 1), ExitDisposition::VerifyAbsent);

        let msi = resolved(&app(
            "Demo",
            AppSource::Registry,
            r"msiexec.exe /x {11111111-2222-3333-4444-555555555555}",
        ));
        assert_eq!(
            classify_exit(Some(msi), 1605),
            ExitDisposition::VerifyAbsent
        );
        assert_eq!(classify_exit(Some(msi), 3010), ExitDisposition::Reboot);
        assert_eq!(classify_exit(Some(msi), 1641), ExitDisposition::Reboot);

        let squirrel = resolved(&app(
            "Discord",
            AppSource::Registry,
            r#""C:\Users\me\AppData\Local\Discord\Update.exe" --uninstall"#,
        ));
        assert_eq!(
            classify_exit(Some(squirrel), 5),
            ExitDisposition::VerifyAbsent
        );
        assert!(squirrel.process_behavior.wait_for_spawned_children);
        assert!(!squirrel.process_behavior.async_detach_grace.is_zero());
        assert!(chrome.process_behavior.wait_for_spawned_children);
        assert!(!chrome.process_behavior.async_detach_grace.is_zero());

        let launcher = resolved(&app("Game", AppSource::Steam, "steam://uninstall/730"));
        assert_eq!(classify_exit(Some(launcher), 5), ExitDisposition::Retryable);

        assert_eq!(classify_exit(None, 0), ExitDisposition::Success);
        assert_eq!(classify_exit(None, 3010), ExitDisposition::Reboot);
        assert_eq!(classify_exit(None, 99), ExitDisposition::VerifyAbsent);
    }

    #[test]
    fn user_override_wins_only_over_quirk_synthesized_defaults() {
        use crate::command::parse_command;
        use crate::test_support::InMemoryFileSystem;

        let fs = InMemoryFileSystem::new().with_file(r"C:\Demo\unins000.exe", b"MZ");
        let mut entry = app("Demo", AppSource::Registry, r#""C:\Demo\unins000.exe""#);
        let rule = resolved(&entry);
        let parsed_normal = parse_command(entry.uninstall_string.as_deref().unwrap(), &fs);
        let synthesized = rule.synthesize_quiet(&parsed_normal).unwrap();
        entry.quiet_uninstall_string = Some(synthesized);
        let user_override = vec!["/S".to_string()];
        assert_eq!(
            quiet_command_base(&entry, &fs, &user_override),
            entry.uninstall_string.as_deref(),
            "the synthesized quirk default yields to explicit user flags"
        );

        entry.quiet_uninstall_string = Some(r#""C:\Demo\unins000.exe" /CUSTOM_QUIET"#.to_string());
        assert_eq!(
            quiet_command_base(&entry, &fs, &user_override),
            Some(r#""C:\Demo\unins000.exe" /CUSTOM_QUIET"#),
            "an explicit recorded QuietUninstallString is preserved"
        );
        assert_eq!(
            quiet_command_base(&entry, &fs, &[]),
            Some(r#""C:\Demo\unins000.exe" /CUSTOM_QUIET"#)
        );
    }

    #[test]
    fn guid_extraction_scans_past_non_guid_braces() {
        let text = r#"setup.exe --note "{not-a-guid}" /X{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}"#;
        assert_eq!(
            extract_guid(text).as_deref(),
            Some("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}")
        );
        assert_eq!(extract_guid(r#"setup.exe "{not-a-guid}""#), None);
    }
}

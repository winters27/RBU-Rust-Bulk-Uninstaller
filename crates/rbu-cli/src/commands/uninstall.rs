use std::collections::{HashMap, HashSet};
use std::io::IsTerminal;
use std::path::Path;

use rbu_core::{
    CleanupEngine, CleanupOptions, CleanupReport, CleanupSummary, ConfidenceLevel, DeleteMode,
    JunkReport, QueueControl, QueueEvent, QueueEvents, QueueItemStatus, QueueResult, QueueSummary,
    RunnerDeps, UninstallOptions, UninstallQueue,
};
use serde::Serialize;

use crate::cli::UninstallArgs;
use crate::context::Context;
use crate::exit::{CommandError, ExitStatus};
use crate::output;

#[derive(Serialize)]
struct UninstallOutput {
    uninstall: QueueSummary,
    cleanup: Option<CleanupView>,
    junk: Option<JunkReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<PresetOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quirks: Option<Vec<QuirkOutput>>,
}

#[derive(Serialize)]
struct QuirkOutput {
    app_id: String,
    #[serde(flatten)]
    info: rbu_core::QuirkInfo,
}

#[derive(Serialize)]
struct CleanupView {
    #[serde(flatten)]
    report: CleanupReport,
    summary: CleanupSummary,
}

#[derive(Serialize)]
struct PresetOutput {
    name: Option<String>,
    format: &'static str,
    matched: usize,
    missing: Vec<String>,
    unmatched_rules: Vec<String>,
    ignored_rules: Vec<rbu_core::BculIgnoredRule>,
    ignored_count: usize,
}

pub fn run(args: UninstallArgs, context: &Context) -> Result<ExitStatus, CommandError> {
    if args.targets.is_empty() && args.preset.is_none() {
        return Err(CommandError::fatal(
            "provide at least one APP_ID_OR_LIST_FILE or --preset <PATH>",
            args.json,
        ));
    }
    if args.preset.is_some() && !args.targets.is_empty() {
        return Err(CommandError::fatal(
            "--preset cannot be combined with explicit app targets",
            args.json,
        ));
    }
    let target_ids = if args.preset.is_none() {
        Some(resolve_targets(&args.targets, args.json)?)
    } else {
        None
    };
    let (include_windows_features, include_windows_updates) =
        uninstall_windows_component_scope(&args, target_ids.as_deref().unwrap_or(&[]));
    let discovered = context
        .discovery_with_options(include_windows_features, include_windows_updates)
        .discover();
    for failure in &discovered.failures {
        eprintln!("warning: {}: {}", failure.provider, failure.message);
    }

    let mut preset_output = None;
    let mut selected = if let Some(path) = args.preset.as_deref() {
        let loaded = load_preset_selection(path, &discovered.apps, args.json)?;
        if loaded.format == "bcul" {
            if !args.json {
                eprintln!(
                    ".bcul import: {} installed app(s) matched",
                    loaded.selected.len()
                );
                if !loaded.unmatched_rules.is_empty() {
                    eprintln!(
                        "warning: .bcul rule(s) matched no installed app: {}",
                        loaded.unmatched_rules.join(", ")
                    );
                }
                if !loaded.ignored_rules.is_empty() {
                    eprintln!(
                        "info: {} command/unsupported .bcul rule(s) safely ignored; RBU only uses its own freshly discovered uninstall commands",
                        loaded.ignored_rules.len()
                    );
                    for rule in &loaded.ignored_rules {
                        eprintln!("  - {}: {}", rule.rule, rule.reason);
                    }
                }
            }
        } else if !loaded.missing.is_empty() && !args.json {
            eprintln!(
                "warning: preset app(s) not installed: {}",
                loaded.missing.join(", ")
            );
        }
        let ignored_count = loaded.ignored_rules.len();
        preset_output = Some(PresetOutput {
            name: loaded.name,
            format: loaded.format,
            matched: loaded.selected.len(),
            missing: loaded.missing,
            unmatched_rules: loaded.unmatched_rules,
            ignored_rules: loaded.ignored_rules,
            ignored_count,
        });
        loaded.selected
    } else {
        let target_ids = target_ids.expect("explicit targets resolved above");
        let by_id: HashMap<String, rbu_core::AppEntry> = discovered
            .apps
            .iter()
            .cloned()
            .map(|app| (app.id.to_ascii_lowercase(), app))
            .collect();
        let mut seen = HashSet::new();
        let mut selected = Vec::new();
        let mut unknown = Vec::new();
        for id in &target_ids {
            if !seen.insert(id.to_ascii_lowercase()) {
                continue;
            }
            match by_id.get(&id.to_ascii_lowercase()) {
                Some(app) => selected.push(app.clone()),
                None => unknown.push(id.clone()),
            }
        }
        if !unknown.is_empty() {
            return Err(CommandError::fatal(
                format!("application id(s) not found: {}", unknown.join(", ")),
                args.json,
            ));
        }
        selected
    };
    if let Some(source) = args.source {
        selected.retain(|app| app.source == source);
        if selected.is_empty() {
            return Err(CommandError::fatal(
                format!("no selected applications match source {source:?}"),
                args.json,
            ));
        }
    }

    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let options = uninstall_options(&args, interactive);

    let (eligible, noninteractive_skipped): (Vec<_>, Vec<_>) = if args.dry_run || interactive {
        (selected.clone(), Vec::new())
    } else {
        selected.iter().cloned().partition(can_run_noninteractive)
    };
    let dry_run_quirks = args.dry_run.then(|| quirk_outputs(&eligible));

    let had_eligible = !eligible.is_empty();
    let mut summary = if had_eligible {
        run_queue(eligible, options, context.runner_deps(), args.json)?
    } else {
        QueueSummary::default()
    };
    for app in noninteractive_skipped {
        if !args.json {
            eprintln!(
                "skipping {}: no silent uninstall command in non-interactive mode",
                app.display_name
            );
        }
        let mut result = QueueResult::new(
            app.id,
            app.display_name,
            app.installer_type,
            QueueItemStatus::Skipped,
        );
        result.message = Some("no silent uninstall command in non-interactive mode".into());
        summary.results.push(result);
    }

    let cleanup = if let Some(level) = args.remove_junk {
        Some(run_cleanup(
            level,
            args.dry_run,
            args.delete_on_reboot,
            args.include_app_data,
            &discovered.apps,
            &summary,
            context,
        ))
    } else {
        None
    };
    let junk = cleanup.as_ref().map(|(_, report)| report.clone());
    let cleanup_report = cleanup.map(|(cleanup, _)| cleanup);

    let status = status_for(&summary, cleanup_report.as_ref(), args.dry_run);

    if args.json {
        output::print_json(
            &UninstallOutput {
                uninstall: summary,
                cleanup: cleanup_report.map(|report| CleanupView {
                    summary: report.summary(),
                    report,
                }),
                junk,
                preset: preset_output,
                quirks: dry_run_quirks,
            },
            true,
        )?;
    } else {
        print_text_summary(&summary, cleanup_report.as_ref(), dry_run_quirks.as_deref())?;
    }
    Ok(status)
}

fn quirk_outputs(apps: &[rbu_core::AppEntry]) -> Vec<QuirkOutput> {
    apps.iter()
        .filter_map(|app| {
            rbu_core::resolve_quirk(app).map(|quirk| QuirkOutput {
                app_id: app.id.clone(),
                info: quirk.info(),
            })
        })
        .collect()
}

/// Which opt-in Windows component providers this uninstall must query.
///
/// Ordinary app uninstalls never pay WMI/CBS startup cost. A component
/// provider is requested only when `--source` names it, an explicit target id
/// uses its `winfeature:`/`winupdate:` prefix, or a preset/wildcard rule can
/// select it.
fn uninstall_windows_component_scope(args: &UninstallArgs, target_ids: &[String]) -> (bool, bool) {
    match args.source {
        Some(rbu_core::AppSource::WindowsFeature) => return (true, false),
        Some(rbu_core::AppSource::WindowsUpdate) => return (false, true),
        Some(_) => return (false, false),
        None => {}
    }

    let mut scope = (false, false);
    for id in target_ids {
        merge_component_scope(&mut scope, target_id_scope(id));
    }
    if let Some(path) = args.preset.as_deref() {
        merge_component_scope(&mut scope, preset_file_scope(path));
    }
    scope
}

fn merge_component_scope(target: &mut (bool, bool), source: (bool, bool)) {
    target.0 |= source.0;
    target.1 |= source.1;
}

fn target_id_scope(raw: &str) -> (bool, bool) {
    let value = raw.trim().to_ascii_lowercase();
    let mut features = value.starts_with("winfeature:");
    let mut updates = value.starts_with("winupdate:");
    if value.contains('*') || value.contains('?') {
        if value.contains("winfeature") {
            features = true;
        } else if value.contains("winupdate") {
            updates = true;
        } else {
            features = true;
            updates = true;
        }
    }
    (features, updates)
}

fn text_component_hint(raw: &str) -> (bool, bool) {
    let value = raw.to_ascii_lowercase();
    let features = value.contains("windows feature")
        || value.contains("windows-feature")
        || value.contains("winfeature:")
        || value.contains("windowsfeature");
    let updates = value.contains("windows update")
        || value.contains("windows-update")
        || value.contains("winupdate:")
        || value.contains("windowsupdate")
        || value.trim_start().starts_with("kb");
    (features, updates)
}

fn source_scope(raw: &str) -> (bool, bool) {
    let compact: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    (compact == "windowsfeature", compact == "windowsupdate")
}

fn rbul_preset_scope(preset: &rbu_core::RbulPreset) -> (bool, bool) {
    let mut scope = (false, false);
    for reference in &preset.apps {
        if let Some(source) = reference.source.as_deref() {
            merge_component_scope(&mut scope, source_scope(source));
        }
        merge_component_scope(&mut scope, target_id_scope(&reference.id));
        merge_component_scope(&mut scope, text_component_hint(&reference.name));
    }
    let filters = &preset.filters;
    for source in &filters.sources {
        merge_component_scope(&mut scope, source_scope(source));
    }
    for id in &filters.ids {
        merge_component_scope(&mut scope, target_id_scope(id));
    }
    for name in filters.names.iter().chain(filters.publishers.iter()) {
        merge_component_scope(&mut scope, text_component_hint(name));
    }
    // Filter rules without a source/name/id restriction can match every app;
    // only a source/name hint above proves a Windows component is wanted.
    scope
}

fn preset_file_scope(path: &Path) -> (bool, bool) {
    let is_bcul = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bcul"));
    let Ok(text) = std::fs::read_to_string(path) else {
        return (false, false);
    };
    if is_bcul {
        return text_component_hint(&text);
    }
    rbu_core::parse_preset_json(&text).map_or((false, false), |preset| rbul_preset_scope(&preset))
}

fn resolve_targets(targets: &[String], json: bool) -> Result<Vec<String>, CommandError> {
    if targets.len() == 1 && Path::new(&targets[0]).is_file() {
        let text = std::fs::read_to_string(&targets[0]).map_err(|error| {
            CommandError::fatal(
                format!("failed to read target list {}: {error}", targets[0]),
                json,
            )
        })?;
        // `rbu_core::parse_app_id_list` is the reader the GUI's export is
        // tested against, so a list written by either surface always parses.
        let ids = rbu_core::parse_app_id_list(&text);
        if ids.is_empty() {
            return Err(CommandError::fatal(
                format!("target list is empty: {}", targets[0]),
                json,
            ));
        }
        return Ok(ids);
    }
    Ok(targets.to_vec())
}

fn can_run_noninteractive(app: &rbu_core::AppEntry) -> bool {
    app.source == rbu_core::AppSource::AppX || app.quiet_uninstall_string.is_some()
}

fn select_preset_apps(
    preset: &rbu_core::RbulPreset,
    apps: &[rbu_core::AppEntry],
) -> (Vec<rbu_core::AppEntry>, Vec<String>) {
    let resolution = rbu_core::resolve_preset(preset, apps);
    let selected = resolution
        .selected
        .iter()
        .filter_map(|index| apps.get(*index))
        .cloned()
        .collect();
    (selected, resolution.missing)
}

struct LoadedPresetSelection {
    name: Option<String>,
    format: &'static str,
    selected: Vec<rbu_core::AppEntry>,
    missing: Vec<String>,
    unmatched_rules: Vec<String>,
    ignored_rules: Vec<rbu_core::BculIgnoredRule>,
}

fn load_preset_selection(
    path: &Path,
    apps: &[rbu_core::AppEntry],
    json: bool,
) -> Result<LoadedPresetSelection, CommandError> {
    let is_bcul = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bcul"));
    if is_bcul {
        let metadata = std::fs::metadata(path).map_err(|error| {
            CommandError::fatal(
                format!("failed to read .bcul list {}: {error}", path.display()),
                json,
            )
        })?;
        if metadata.len() > rbu_core::MAX_BCUL_BYTES as u64 {
            return Err(CommandError::fatal(
                format!(
                    ".bcul file is too large ({} bytes); maximum is {} bytes",
                    metadata.len(),
                    rbu_core::MAX_BCUL_BYTES
                ),
                json,
            ));
        }
        let bytes = std::fs::read(path).map_err(|error| {
            CommandError::fatal(
                format!("failed to read .bcul list {}: {error}", path.display()),
                json,
            )
        })?;
        let result = rbu_core::import_bcul(&bytes, apps)
            .map_err(|error| CommandError::fatal(error, json))?;
        let selected: Vec<rbu_core::AppEntry> = result
            .matched_ids
            .iter()
            .filter_map(|id| apps.iter().find(|app| app.id == *id))
            .cloned()
            .collect();
        if selected.is_empty() {
            return Err(CommandError::fatal(
                "bcul list matched no installed applications",
                json,
            ));
        }
        return Ok(LoadedPresetSelection {
            name: path
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToOwned::to_owned),
            format: "bcul",
            selected,
            missing: Vec::new(),
            unmatched_rules: result.unmatched_rules,
            ignored_rules: result.ignored_rules,
        });
    }
    let text = std::fs::read_to_string(path).map_err(|error| {
        CommandError::fatal(
            format!("failed to read preset {}: {error}", path.display()),
            json,
        )
    })?;
    let preset =
        rbu_core::parse_preset_json(&text).map_err(|error| CommandError::fatal(error, json))?;
    let (selected, missing) = select_preset_apps(&preset, apps);
    if selected.is_empty() {
        return Err(CommandError::fatal(
            "preset matched no installed applications",
            json,
        ));
    }
    Ok(LoadedPresetSelection {
        name: preset.name,
        format: "rbul",
        selected,
        missing,
        unmatched_rules: Vec::new(),
        ignored_rules: Vec::new(),
    })
}

/// Translate the command-line flags into the queue options the core runner
/// understands. `--kill-locking` is the CLI spelling of the GUI's
/// `kill_locking` wizard option.
fn uninstall_options(args: &UninstallArgs, interactive: bool) -> UninstallOptions {
    UninstallOptions {
        dry_run: args.dry_run,
        quiet: args.quiet || !interactive,
        create_restore_point: args.restore_point,
        auto_kill_locking_processes: args.kill_locking,
        ..UninstallOptions::default()
    }
}

fn run_queue(
    apps: Vec<rbu_core::AppEntry>,
    options: UninstallOptions,
    deps: RunnerDeps,
    json: bool,
) -> Result<QueueSummary, CommandError> {
    let (queue, events) = UninstallQueue::new(apps, options, deps);
    let handle = std::thread::spawn(move || queue.run());
    let QueueEvents { events, control } = events;
    let mut finished = None;
    for event in events {
        if !json {
            print_progress(&event);
        }
        match event {
            QueueEvent::AppAwaitingKillConsent { .. } => {
                let _ = control.send(QueueControl::SkipCurrent);
                if !json {
                    eprintln!("  locking processes detected; skipping (non-interactive)");
                }
            }
            QueueEvent::Finished { summary } => {
                finished = Some(summary);
                break;
            }
            _ => {}
        }
    }
    let summary = handle
        .join()
        .map_err(|_| CommandError::fatal("uninstall worker panicked", json))?;
    Ok(finished.unwrap_or(summary))
}

fn print_progress(event: &QueueEvent) {
    match event {
        QueueEvent::Started { total, dry_run } => {
            eprintln!(
                "{} application(s){}",
                total,
                if *dry_run { " (dry run)" } else { "" }
            );
        }
        QueueEvent::RestorePointCreating => eprintln!("creating restore point"),
        QueueEvent::RestorePointCreated => eprintln!("restore point created"),
        QueueEvent::RestorePointFailed { message } => eprintln!("restore point failed: {message}"),
        QueueEvent::AppStarted { display_name, .. } => eprintln!("uninstalling {display_name}"),
        QueueEvent::AppRetrying {
            attempt,
            reason,
            delay_ms,
            ..
        } => eprintln!("  retry {attempt} after {delay_ms} ms: {reason}"),
        QueueEvent::AppAwaitingKillConsent { .. } => {}
        QueueEvent::AppKillingProcesses { processes, .. } => {
            eprintln!("  terminating {} locking process(es)", processes.len());
        }
        QueueEvent::AppFinished { result } => eprintln!("{}", finished_line(result)),
        QueueEvent::Finished { .. } => {}
    }
}

/// Progress line for one finished app. A skip carries its free-text reason on
/// the result, and printing it keeps the CLI from silently dropping why an app
/// was skipped.
fn finished_line(result: &QueueResult) -> String {
    let label = queue_status_label(result.status);
    let reason = match result.status {
        QueueItemStatus::Skipped => result
            .message
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty()),
        _ => None,
    };
    match reason {
        Some(reason) => format!("  {}: {label} ({reason})", result.display_name),
        None => format!("  {}: {label}", result.display_name),
    }
}

fn queue_status_label(status: QueueItemStatus) -> &'static str {
    match status {
        QueueItemStatus::Pending => "pending",
        QueueItemStatus::Running => "running",
        QueueItemStatus::Succeeded => "succeeded",
        QueueItemStatus::RebootRequired => "reboot required",
        QueueItemStatus::Failed => "failed",
        QueueItemStatus::TimedOut => "timed out",
        QueueItemStatus::Skipped => "skipped",
        QueueItemStatus::DryRun => "dry run",
        QueueItemStatus::Cancelled => "cancelled",
    }
}

fn cleanup_status_label(status: rbu_core::CleanupStatus) -> &'static str {
    match status {
        rbu_core::CleanupStatus::Cleaned => "cleaned",
        rbu_core::CleanupStatus::Recycled => "recycled",
        rbu_core::CleanupStatus::ScheduledOnReboot => "scheduled for reboot",
        rbu_core::CleanupStatus::Skipped => "skipped",
        rbu_core::CleanupStatus::Failed => "failed",
        rbu_core::CleanupStatus::DryRun => "dry run",
    }
}

fn job_statuses(dry_run: bool) -> impl Fn(QueueItemStatus) -> bool {
    move |status| {
        matches!(
            status,
            QueueItemStatus::Succeeded | QueueItemStatus::RebootRequired
        ) || (dry_run && status == QueueItemStatus::DryRun)
    }
}

fn junk_partition(
    apps: &[rbu_core::AppEntry],
    summary: &QueueSummary,
    dry_run: bool,
) -> (Vec<rbu_core::AppEntry>, Vec<rbu_core::AppEntry>) {
    let accepted: HashSet<&str> = summary
        .results
        .iter()
        .filter(|result| job_statuses(dry_run)(result.status))
        .map(|result| result.app_id.as_str())
        .collect();
    let mut uninstalled = Vec::new();
    let mut remaining = Vec::new();
    for app in apps {
        if accepted.contains(app.id.as_str()) {
            uninstalled.push(app.clone());
        } else {
            remaining.push(app.clone());
        }
    }
    (uninstalled, remaining)
}

fn run_cleanup(
    level: ConfidenceLevel,
    dry_run: bool,
    delete_on_reboot: bool,
    include_app_data: bool,
    apps: &[rbu_core::AppEntry],
    summary: &QueueSummary,
    context: &Context,
) -> (CleanupReport, JunkReport) {
    let (uninstalled, remaining) = junk_partition(apps, summary, dry_run);
    let junk = context.junk_scanner().scan(&uninstalled, &remaining);

    let backup_root = context
        .paths
        .local_appdata
        .as_ref()
        .map(|root: &std::path::PathBuf| {
            rbu_core::footprint::backups_root_in(root)
                .join(format!("uninstall-{}", crate::commands::unix_seconds()))
        });
    let options = CleanupOptions {
        min_confidence: level,
        allow_questionable: level <= ConfidenceLevel::Questionable,
        delete_mode: DeleteMode::RecycleBin,
        delete_on_reboot,
        include_app_data,
        backup_root,
        dry_run,
        ..CleanupOptions::default()
    };
    let cleanup = CleanupEngine::new(
        context.fs.clone(),
        context.registry.clone(),
        context.registry_writer.clone(),
        context.remover.clone(),
        context.writer.clone(),
        context.paths.clone(),
        options,
    )
    .with_reboot_deleter(context.reboot_deleter())
    .run(&junk.candidates, &uninstalled, &remaining);
    (cleanup, junk)
}

fn status_for(
    summary: &QueueSummary,
    cleanup: Option<&CleanupReport>,
    dry_run: bool,
) -> ExitStatus {
    if dry_run {
        return ExitStatus::Success;
    }
    if summary.aborted {
        return ExitStatus::Failure;
    }
    let cleanup_failed = cleanup.is_some_and(|report| {
        report.aborted
            || report
                .results
                .iter()
                .any(|result| result.status == rbu_core::CleanupStatus::Failed)
    });
    if summary.failed() > 0 || summary.skipped() > 0 || cleanup_failed {
        return ExitStatus::Partial;
    }
    // Nothing failed, but the machine is not clean until Windows restarts.
    if cleanup.is_some_and(rbu_core::CleanupReport::reboot_recommended) {
        return ExitStatus::Reboot;
    }
    if summary.reboot_required() > 0 {
        return ExitStatus::Reboot;
    }
    ExitStatus::Success
}

fn print_text_summary(
    summary: &QueueSummary,
    cleanup: Option<&CleanupReport>,
    quirks: Option<&[QuirkOutput]>,
) -> Result<(), CommandError> {
    output::print_text(&render_text_summary(summary, cleanup, quirks))
}

fn render_text_summary(
    summary: &QueueSummary,
    cleanup: Option<&CleanupReport>,
    quirks: Option<&[QuirkOutput]>,
) -> String {
    let mut text = String::from("STATUS\tAPP_ID\tNAME\tMESSAGE\n");
    for result in &summary.results {
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            queue_status_label(result.status),
            output::cell(&result.app_id),
            output::cell(&result.display_name),
            output::cell(result.message.as_deref().unwrap_or("")),
        ));
    }
    if let Some(quirks) = quirks.filter(|quirks| !quirks.is_empty()) {
        text.push_str("\nQUIRK\tAPP_ID\tID\tLABEL\tNOTE\n");
        for quirk in quirks {
            text.push_str(&format!(
                "quirk\t{}\t{}\t{}\t{}\n",
                output::cell(&quirk.app_id),
                output::cell(&quirk.info.id),
                output::cell(&quirk.info.label),
                output::cell(quirk.info.user_note.as_deref().unwrap_or("")),
            ));
        }
    }
    if let Some(cleanup) = cleanup {
        text.push_str("\nCLEANUP\tKIND\tDISPLAY\tMESSAGE\n");
        for result in &cleanup.results {
            text.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                cleanup_status_label(result.status),
                result.kind.label(),
                output::cell(&result.display),
                output::cell(&result.message),
            ));
        }
        let kept = cleanup
            .results
            .iter()
            .filter(|item| item.message == "application data requires explicit selection")
            .count();
        if kept > 0 {
            text.push_str(&format!("Kept {kept} application data folder(s). Review their contents before using --include-app-data.\n"));
        }
        if cleanup.reboot_recommended() {
            text.push_str(&format!(
                "\n{} item(s) scheduled for deletion on reboot; restart Windows to complete removal (RBU will not reboot automatically)\n",
                cleanup.scheduled_on_reboot()
            ));
        }
        if let Some(directory) = &cleanup.backup_directory {
            text.push_str(&format!("\nregistry backup: {}\n", directory.display()));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbu_core::AppEntry;

    fn app(id: &str) -> AppEntry {
        AppEntry::new(id, id, rbu_core::AppSource::Registry)
    }

    fn result(id: &str, status: QueueItemStatus) -> QueueResult {
        QueueResult::new(id, id, rbu_core::InstallerType::Unknown, status)
    }

    #[test]
    fn junk_partition_keeps_only_completed_uninstalls() {
        let apps = vec![app("ok"), app("reboot"), app("failed"), app("skipped")];
        let summary = QueueSummary {
            results: vec![
                result("ok", QueueItemStatus::Succeeded),
                result("reboot", QueueItemStatus::RebootRequired),
                result("failed", QueueItemStatus::Failed),
                result("skipped", QueueItemStatus::Skipped),
            ],
            aborted: false,
        };
        let (uninstalled, remaining) = junk_partition(&apps, &summary, false);
        assert_eq!(
            uninstalled
                .iter()
                .map(|app| app.id.as_str())
                .collect::<Vec<_>>(),
            ["ok", "reboot"]
        );
        assert_eq!(
            remaining
                .iter()
                .map(|app| app.id.as_str())
                .collect::<Vec<_>>(),
            ["failed", "skipped"]
        );
    }

    #[test]
    fn junk_partition_accepts_dry_run_only_in_dry_run() {
        let apps = vec![app("planned")];
        let summary = QueueSummary {
            results: vec![result("planned", QueueItemStatus::DryRun)],
            aborted: false,
        };
        assert!(junk_partition(&apps, &summary, false).0.is_empty());
        assert_eq!(junk_partition(&apps, &summary, true).0.len(), 1);
    }

    #[test]
    fn dry_run_quirks_are_rendered_in_text_and_json_only_when_matched() {
        let mut matched =
            rbu_core::AppEntry::new("inno-demo", "Inno Demo", rbu_core::AppSource::Registry);
        matched.uninstall_string = Some(r#""C:\Demo\unins000.exe""#.into());
        let plain = app("plain-demo");

        let quirks = quirk_outputs(&[matched.clone(), plain.clone()]);
        assert_eq!(quirks.len(), 1);
        assert_eq!(quirks[0].info.id, "inno-setup");
        assert_eq!(quirks[0].info.label, "Inno Setup");

        let summary = QueueSummary {
            results: vec![
                result("inno-demo", QueueItemStatus::DryRun),
                result("plain-demo", QueueItemStatus::DryRun),
            ],
            aborted: false,
        };
        let text = render_text_summary(&summary, None, Some(&quirks));
        assert!(text.contains("QUIRK\tAPP_ID\tID\tLABEL\tNOTE"));
        assert!(text.contains("inno-setup"), "{text}");
        assert!(text.contains("Inno Setup"), "{text}");
        assert!(
            text.contains("Inno Setup uninstaller: appends missing /VERYSILENT"),
            "{text}"
        );

        let json = serde_json::to_value(UninstallOutput {
            uninstall: summary,
            cleanup: None,
            junk: None,
            preset: None,
            quirks: Some(quirks),
        })
        .unwrap();
        assert_eq!(json["quirks"][0]["app_id"], "inno-demo");
        assert_eq!(json["quirks"][0]["id"], "inno-setup");
        assert_eq!(json["quirks"][0]["label"], "Inno Setup");
        assert!(json["quirks"][0]["user_note"]
            .as_str()
            .unwrap_or("")
            .contains("/VERYSILENT"));

        assert!(quirk_outputs(&[plain]).is_empty());
    }

    #[test]
    fn skipped_only_run_is_partial_not_failure() {
        let summary = QueueSummary {
            results: vec![result("skipped", QueueItemStatus::Skipped)],
            aborted: false,
        };
        assert_eq!(status_for(&summary, None, false), ExitStatus::Partial);
    }

    #[test]
    fn skipped_finished_line_includes_the_reason() {
        let mut skipped = result("demo", QueueItemStatus::Skipped);
        skipped.display_name = "Demo App".into();
        skipped.message = Some("uninstaller executable missing".into());
        let line = finished_line(&skipped);
        assert!(line.contains("Demo App"), "{line}");
        assert!(line.contains("skipped"), "{line}");
        assert!(
            line.contains("uninstaller executable missing"),
            "users must see why the app was skipped: {line}"
        );
    }

    #[test]
    fn finished_line_only_shows_reasons_for_skips() {
        let mut blank = result("demo", QueueItemStatus::Skipped);
        blank.message = Some("   ".into());
        assert_eq!(finished_line(&blank), "  demo: skipped");

        let mut succeeded = result("demo", QueueItemStatus::Succeeded);
        succeeded.message = Some("uninstaller exited 0".into());
        assert_eq!(finished_line(&succeeded), "  demo: succeeded");
    }

    #[test]
    fn noninteractive_allows_appx_without_quiet_string() {
        let mut appx = app("appx");
        appx.source = rbu_core::AppSource::AppX;
        assert!(can_run_noninteractive(&appx));

        let mut registry = app("registry");
        registry.source = rbu_core::AppSource::Registry;
        assert!(!can_run_noninteractive(&registry));
        registry.quiet_uninstall_string = Some("uninstall.exe /S".into());
        assert!(can_run_noninteractive(&registry));
    }

    #[test]
    fn kill_locking_maps_onto_the_queue_option() {
        let mut args = UninstallArgs {
            targets: vec!["app-1".into()],
            preset: None,
            source: None,
            quiet: false,
            remove_junk: None,
            include_app_data: false,
            restore_point: false,
            kill_locking: false,
            delete_on_reboot: false,
            dry_run: false,
            json: false,
        };
        assert!(!uninstall_options(&args, true).auto_kill_locking_processes);

        args.kill_locking = true;
        assert!(uninstall_options(&args, true).auto_kill_locking_processes);
    }

    #[test]
    fn noninteractive_runs_force_quiet_mode() {
        let args = UninstallArgs {
            targets: vec!["app-1".into()],
            preset: None,
            source: None,
            quiet: false,
            remove_junk: None,
            include_app_data: false,
            restore_point: false,
            kill_locking: false,
            delete_on_reboot: false,
            dry_run: false,
            json: false,
        };
        assert!(!uninstall_options(&args, true).quiet);
        assert!(uninstall_options(&args, false).quiet);
    }

    #[test]
    fn preset_resolution_selects_installed_apps_and_reports_missing() {
        let apps = vec![app("app-1"), app("app-2")];
        let preset = rbu_core::RbulPreset {
            version: 1,
            name: Some("Demo".into()),
            filters: rbu_core::PresetFilters::default(),
            apps: vec![
                rbu_core::PresetApp {
                    id: "app-2".into(),
                    name: "app-2".into(),
                    publisher: None,
                    source: None,
                },
                rbu_core::PresetApp {
                    id: "missing".into(),
                    name: "Missing App".into(),
                    publisher: None,
                    source: None,
                },
            ],
        };
        let (selected, missing) = select_preset_apps(&preset, &apps);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, "app-2");
        assert_eq!(missing, vec!["Missing App".to_string()]);
    }

    #[test]
    fn preset_loader_handles_v1_filters_missing_apps_and_rejects_bad_files() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rbu-preset-cli-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let apps = vec![app("app-1"), app("app-2")];

        let path = dir.join("filter.rbul");
        std::fs::write(
            &path,
            r#"{"version":1,"name":"Filtered","filters":{"names":["app-2"]}}"#,
        )
        .unwrap();
        let loaded = load_preset_selection(&path, &apps, true).unwrap();
        assert_eq!(loaded.name.as_deref(), Some("Filtered"));
        assert_eq!(loaded.format, "rbul");
        assert_eq!(loaded.selected.len(), 1);
        assert_eq!(loaded.selected[0].id, "app-2");
        assert!(loaded.missing.is_empty());
        assert!(loaded.unmatched_rules.is_empty());
        assert!(loaded.ignored_rules.is_empty());

        // Unknown hook/command JSON fields are ignored, never executed.
        std::fs::write(
            &path,
            r#"{"version":1,"apps":[{"id":"app-1","name":"app-1"},{"id":"gone","name":"Gone"}],"hooks":{"pre":"calc.exe"}}"#,
        )
        .unwrap();
        let loaded = load_preset_selection(&path, &apps, true).unwrap();
        assert_eq!(loaded.selected[0].id, "app-1");
        assert_eq!(loaded.missing, vec!["Gone".to_string()]);

        for raw in [
            r#"{"version":2,"apps":[{"id":"app-1","name":"app-1"}]}"#,
            r#"{"version":0}"#,
            r#"not json"#,
        ] {
            std::fs::write(&path, raw).unwrap();
            assert!(
                load_preset_selection(&path, &apps, true).is_err(),
                "must reject {raw}"
            );
        }

        std::fs::write(
            &path,
            r#"{"version":1,"apps":[{"id":"gone","name":"Gone"}]}"#,
        )
        .unwrap();
        assert!(load_preset_selection(&path, &apps, true).is_err());
        assert!(load_preset_selection(&dir.join("missing.rbul"), &apps, true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bcul_loader_accepts_safe_rules_reports_unmatched_and_ignores_commands() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rbu-bcul-cli-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let apps = vec![app("app-1"), app("app-2")];
        let path = dir.join("devices.bcul");
        let xml = "\u{feff}<?xml version=\"1.0\"?><UninstallList><Filters>\
            <Filter><Name>keep one</Name><Exclude>false</Exclude><ComparisonTargetId>RegistryKeyName</ComparisonTargetId><ComparisonMethod>Equals</ComparisonMethod><FilterText>app-1</FilterText></Filter>\
            <Filter><Name>missing rule</Name><ComparisonTargetId>DisplayName</ComparisonTargetId><ComparisonMethod>Contains</ComparisonMethod><FilterText>No Such App</FilterText></Filter>\
            <Filter><Name>danger</Name><ComparisonTargetId>UninstallString</ComparisonTargetId><ComparisonMethod>Contains</ComparisonMethod><FilterText>calc.exe</FilterText><Command>evil.exe</Command></Filter>\
            </Filters><UninstallString>calc.exe</UninstallString></UninstallList>";
        std::fs::write(&path, xml).unwrap();
        let loaded = load_preset_selection(&path, &apps, true).unwrap();
        assert_eq!(loaded.format, "bcul");
        assert_eq!(loaded.selected.len(), 1);
        assert_eq!(loaded.selected[0].id, "app-1");
        assert!(loaded.missing.is_empty());
        assert_eq!(loaded.unmatched_rules, vec!["missing rule".to_string()]);
        assert!(loaded.ignored_rules.iter().any(|rule| rule
            .reason
            .contains("UninstallString target skipped for safety")));
        assert!(loaded
            .ignored_rules
            .iter()
            .any(|rule| rule.reason.contains("Command field ignored for safety")));
        assert!(!format!("{:?}", loaded.ignored_rules).contains("evil.exe"));
        assert!(!format!("{:?}", loaded.ignored_rules).contains("calc.exe"));

        std::fs::write(
            &path,
            "<!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]><UninstallList/>",
        )
        .unwrap();
        assert!(load_preset_selection(&path, &apps, true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_json_reports_scheduled_on_reboot_distinctly() {
        let paths = vec![
            std::path::PathBuf::from(r"C:\Program Files\Demo\demo.exe"),
            std::path::PathBuf::from(r"C:\Program Files\Demo"),
        ];
        let report = CleanupReport {
            results: vec![rbu_core::CleanupResult {
                candidate_id: "junk:locked".into(),
                kind: rbu_core::JunkKind::InstallDirectory,
                display: r"C:\Program Files\Demo".into(),
                status: rbu_core::CleanupStatus::ScheduledOnReboot,
                message: "locked; 2 path(s) scheduled for deletion on reboot".into(),
            }],
            scheduled_on_reboot_paths: paths.clone(),
            ..CleanupReport::default()
        };
        let view = CleanupView {
            summary: report.summary(),
            report,
        };
        let json = serde_json::to_value(&view).unwrap();

        assert_eq!(json["results"][0]["status"], "scheduled_on_reboot");
        assert_eq!(json["summary"]["deleted"], 0);
        assert_eq!(json["summary"]["failed"], 0);
        assert_eq!(json["summary"]["scheduled_on_reboot"]["count"], 1);
        assert_eq!(
            json["summary"]["scheduled_on_reboot"]["reboot_recommended"],
            true
        );
        assert_eq!(
            json["summary"]["scheduled_on_reboot"]["paths"]
                .as_array()
                .unwrap()
                .len(),
            paths.len()
        );
        assert_eq!(
            status_for(&QueueSummary::default(), Some(&view.report), false),
            ExitStatus::Reboot
        );
    }

    fn plain_uninstall_args() -> UninstallArgs {
        UninstallArgs {
            targets: vec!["app-1".into()],
            preset: None,
            source: None,
            quiet: false,
            remove_junk: None,
            include_app_data: false,
            restore_point: false,
            kill_locking: false,
            delete_on_reboot: false,
            dry_run: false,
            json: false,
        }
    }

    #[test]
    fn uninstall_only_queries_windows_components_when_targeted() {
        let args = plain_uninstall_args();
        assert_eq!(
            uninstall_windows_component_scope(&args, &["app-1".into()]),
            (false, false)
        );

        assert_eq!(
            uninstall_windows_component_scope(&args, &["winfeature:NetFx3".into()]),
            (true, false)
        );
        assert_eq!(
            uninstall_windows_component_scope(&args, &["winupdate:KB5043076".into()]),
            (false, true)
        );
        assert_eq!(
            uninstall_windows_component_scope(&args, &["win*".into()]),
            (true, true)
        );

        let mut by_source = plain_uninstall_args();
        by_source.source = Some(rbu_core::AppSource::WindowsFeature);
        assert_eq!(
            uninstall_windows_component_scope(&by_source, &[]),
            (true, false)
        );

        let mut ordinary_source = plain_uninstall_args();
        ordinary_source.source = Some(rbu_core::AppSource::Registry);
        assert_eq!(
            uninstall_windows_component_scope(
                &ordinary_source,
                &["winfeature:NetFx3".into(), "winupdate:KB5043076".into()]
            ),
            (false, false)
        );
    }

    #[test]
    fn uninstall_preset_scope_detects_component_sources_and_ids() {
        let preset = |source: Option<&str>, ids: Vec<&str>| rbu_core::RbulPreset {
            version: 1,
            name: None,
            filters: rbu_core::PresetFilters {
                ids: ids.into_iter().map(str::to_owned).collect(),
                sources: source.map(str::to_owned).into_iter().collect(),
                ..rbu_core::PresetFilters::default()
            },
            apps: Vec::new(),
        };
        assert_eq!(
            rbul_preset_scope(&preset(None, vec!["app-1"])),
            (false, false)
        );
        assert_eq!(
            rbul_preset_scope(&preset(Some("windows-feature"), Vec::new())),
            (true, false)
        );
        assert_eq!(
            rbul_preset_scope(&preset(None, vec!["winupdate:KB5043076"])),
            (false, true)
        );
    }
}

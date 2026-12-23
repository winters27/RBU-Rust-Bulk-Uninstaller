//! `rbu program-files`: scan unclaimed Program Files folders and remove safe ones.

use std::path::PathBuf;

use rbu_core::{DeleteMode, ProgramFilesCandidate, ProgramFilesDeletion, ProgramFilesReport};
use serde::Serialize;

use crate::cli::ProgramFilesArgs;
use crate::context::Context;
use crate::exit::{CommandError, ExitStatus};
use crate::output;

#[derive(Serialize)]
struct DeletionView {
    path: PathBuf,
    outcome: Option<&'static str>,
    error: Option<String>,
}

#[derive(Serialize)]
struct ProgramFilesOutput {
    dry_run: bool,
    /// True when the command was asked to delete rather than only to scan.
    remove: bool,
    delete_mode: &'static str,
    report: ProgramFilesReport,
    /// Folders the run would delete (dry run) or did delete.
    targets: Vec<PathBuf>,
    deletions: Vec<DeletionView>,
}

pub fn run(args: ProgramFilesArgs, context: &Context) -> Result<ExitStatus, CommandError> {
    validate(&args)?;

    let discovered = context.discovery().discover();
    for failure in &discovered.failures {
        eprintln!("warning: {}: {}", failure.provider, failure.message);
    }
    let remaining = discovered.apps;

    let scanner = rbu_core::ProgramFilesScanner::new(context.fs.clone(), &context.paths)
        .with_services(context.registry.clone());
    let report = scanner.scan(&remaining);
    let targets = select_targets(&report.candidates, &args);

    let mode = if args.permanent {
        DeleteMode::Permanent
    } else {
        DeleteMode::RecycleBin
    };
    let deletions = if args.remove && !args.dry_run {
        scanner.delete(&targets, &remaining, context.remover.as_ref(), mode)
    } else {
        Vec::new()
    };

    let failed = deletions.iter().any(|deletion| deletion.error.is_some());
    render(
        &ProgramFilesOutput {
            dry_run: args.dry_run,
            remove: args.remove,
            delete_mode: delete_mode_label(mode),
            report,
            targets,
            deletions: deletions.iter().map(deletion_view).collect(),
        },
        &args,
        &deletions,
    )?;
    Ok(status_for(failed))
}

/// A run where a folder could not be removed is a partial success.
fn status_for(failed: bool) -> ExitStatus {
    if failed {
        ExitStatus::Partial
    } else {
        ExitStatus::Success
    }
}

/// Reject combinations that would silently ignore an option.
fn validate(args: &ProgramFilesArgs) -> Result<(), CommandError> {
    if args.all && !args.remove && !args.dry_run {
        return Err(CommandError::usage(
            "--all needs --remove (to delete) or --dry-run (to preview)",
        ));
    }
    if !args.path.is_empty() && !args.remove && !args.dry_run {
        return Err(CommandError::usage(
            "--path needs --remove (to delete) or --dry-run (to preview)",
        ));
    }
    if args.all && !args.path.is_empty() {
        return Err(CommandError::usage(
            "--all and --path cannot be combined; --all already covers every reported folder",
        ));
    }
    if args.permanent && !args.remove {
        return Err(CommandError::usage(
            "--permanent only applies when --remove deletes something",
        ));
    }
    Ok(())
}

/// The folders a removal run would touch.
///
/// Explicit `--path` targets win; otherwise the default selection is the empty
/// folders, and `--all` widens that to every folder at or above the confidence
/// floor.
fn select_targets(candidates: &[ProgramFilesCandidate], args: &ProgramFilesArgs) -> Vec<PathBuf> {
    if !args.path.is_empty() {
        return args.path.clone();
    }
    if !args.remove && !args.dry_run {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|candidate| candidate.confidence >= args.min_confidence)
        .filter(|candidate| args.all || candidate.selected_by_default)
        .map(|candidate| candidate.path.clone())
        .collect()
}

fn delete_mode_label(mode: DeleteMode) -> &'static str {
    match mode {
        DeleteMode::RecycleBin => "recycle-bin",
        DeleteMode::Permanent => "permanent",
    }
}

fn deletion_view(deletion: &ProgramFilesDeletion) -> DeletionView {
    DeletionView {
        path: deletion.path.clone(),
        outcome: deletion.outcome.map(|outcome| match outcome {
            rbu_core::RemoveOutcome::Recycled => "recycled",
            rbu_core::RemoveOutcome::PermanentlyDeleted => "permanently-deleted",
        }),
        error: deletion.error.clone(),
    }
}

fn render(
    output: &ProgramFilesOutput,
    args: &ProgramFilesArgs,
    deletions: &[ProgramFilesDeletion],
) -> Result<(), CommandError> {
    if args.json {
        return output::print_json(output, true);
    }

    let mut text = String::from("CONFIDENCE\tEMPTY\tSIZE\tPATH\n");
    let mut shown = 0usize;
    for candidate in &output.report.candidates {
        if candidate.confidence < args.min_confidence {
            continue;
        }
        shown += 1;
        text.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            candidate.confidence.label(),
            if candidate.empty { "yes" } else { "no" },
            candidate.size_bytes,
            output::cell(&candidate.path.display().to_string()),
        ));
    }
    text.push_str(&format!(
        "\n{shown} candidate(s) shown ({} scanned), {} failure(s)\n",
        output.report.candidates.len(),
        output.report.failures.len()
    ));

    if output.remove || output.dry_run {
        text.push_str(&format!(
            "\n{} target(s), {} mode{}\n",
            output.targets.len(),
            output.delete_mode,
            if output.dry_run { " (dry run)" } else { "" },
        ));
        if output.dry_run {
            for path in &output.targets {
                text.push_str(&format!("would remove\t{}\n", path.display()));
            }
        } else {
            for deletion in deletions {
                text.push_str(&format!(
                    "{}\t{}\t{}\n",
                    if deletion.error.is_some() {
                        "failed"
                    } else {
                        "removed"
                    },
                    output::cell(&deletion.path.display().to_string()),
                    output::cell(deletion.error.as_deref().unwrap_or("")),
                ));
            }
        }
    }
    for failure in &output.report.failures {
        eprintln!("warning: {}: {}", failure.label, failure.message);
    }
    output::print_text(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rbu_core::ConfidenceLevel;

    fn candidate(name: &str, confidence: ConfidenceLevel, selected: bool) -> ProgramFilesCandidate {
        ProgramFilesCandidate {
            path: PathBuf::from(format!(r"c:\Program Files\{name}")),
            size_bytes: 10,
            file_count: 1,
            confidence,
            reasons: vec!["test".into()],
            selected_by_default: selected,
            empty: selected,
        }
    }

    fn args() -> ProgramFilesArgs {
        ProgramFilesArgs {
            remove: false,
            all: false,
            path: Vec::new(),
            min_confidence: ConfidenceLevel::Good,
            permanent: false,
            dry_run: false,
            json: false,
        }
    }

    #[test]
    fn listing_mode_selects_nothing() {
        let candidates = vec![candidate("Empty", ConfidenceLevel::VeryGood, true)];
        assert!(select_targets(&candidates, &args()).is_empty());
    }

    #[test]
    fn remove_targets_the_default_selection_at_or_above_the_floor() {
        let candidates = vec![
            candidate("Empty", ConfidenceLevel::VeryGood, true),
            candidate("Leftover", ConfidenceLevel::Questionable, false),
        ];
        let mut options = args();
        options.remove = true;
        assert_eq!(
            select_targets(&candidates, &options),
            [PathBuf::from(r"c:\Program Files\Empty")]
        );
    }

    #[test]
    fn all_widens_the_target_set_to_the_confidence_floor() {
        let candidates = vec![
            candidate("Empty", ConfidenceLevel::VeryGood, true),
            candidate("Leftover", ConfidenceLevel::Questionable, false),
            candidate("Junk", ConfidenceLevel::Bad, false),
        ];
        let mut options = args();
        options.remove = true;
        options.all = true;
        options.min_confidence = ConfidenceLevel::Bad;
        assert_eq!(select_targets(&candidates, &options).len(), 3);

        options.min_confidence = ConfidenceLevel::Questionable;
        assert_eq!(select_targets(&candidates, &options).len(), 2);
    }

    #[test]
    fn dry_run_previews_the_same_default_selection() {
        let candidates = vec![candidate("Empty", ConfidenceLevel::VeryGood, true)];
        let mut options = args();
        options.dry_run = true;
        assert_eq!(select_targets(&candidates, &options).len(), 1);
    }

    #[test]
    fn explicit_paths_win_over_the_scanned_selection() {
        let candidates = vec![candidate("Empty", ConfidenceLevel::VeryGood, true)];
        let mut options = args();
        options.remove = true;
        options.path = vec![PathBuf::from(r"c:\Program Files\Chosen")];
        assert_eq!(
            select_targets(&candidates, &options),
            [PathBuf::from(r"c:\Program Files\Chosen")]
        );
    }

    #[test]
    fn validate_rejects_options_that_would_be_ignored() {
        let mut all_without_action = args();
        all_without_action.all = true;
        assert!(validate(&all_without_action).is_err());

        let mut path_without_action = args();
        path_without_action.path = vec![PathBuf::from(r"c:\Program Files\Chosen")];
        assert!(validate(&path_without_action).is_err());

        let mut permanent_without_remove = args();
        permanent_without_remove.permanent = true;
        assert!(validate(&permanent_without_remove).is_err());

        let mut both = args();
        both.remove = true;
        both.all = true;
        both.path = vec![PathBuf::from(r"c:\Program Files\Chosen")];
        assert!(validate(&both).is_err());
    }

    #[test]
    fn a_partial_removal_reports_partial_success() {
        assert_eq!(status_for(true), ExitStatus::Partial);
        assert_eq!(status_for(false), ExitStatus::Success);
    }

    #[test]
    fn json_keeps_the_documented_shape() {
        let output = ProgramFilesOutput {
            dry_run: true,
            remove: false,
            delete_mode: "recycle-bin",
            report: ProgramFilesReport {
                candidates: vec![candidate("Empty", ConfidenceLevel::VeryGood, true)],
                failures: Vec::new(),
                roots: vec![PathBuf::from(r"c:\Program Files")],
            },
            targets: vec![PathBuf::from(r"c:\Program Files\Empty")],
            deletions: vec![DeletionView {
                path: PathBuf::from(r"c:\Program Files\Empty"),
                outcome: Some("recycled"),
                error: None,
            }],
        };
        let value = serde_json::to_value(output).unwrap();
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["delete_mode"], "recycle-bin");
        assert_eq!(value["targets"][0], r"c:\Program Files\Empty");
        assert_eq!(value["deletions"][0]["outcome"], "recycled");
        assert_eq!(value["report"]["candidates"][0]["empty"], true);
    }

    #[test]
    fn validate_accepts_the_documented_combinations() {
        let mut remove_all = args();
        remove_all.remove = true;
        remove_all.all = true;
        remove_all.permanent = true;
        assert!(validate(&remove_all).is_ok());

        let mut preview = args();
        preview.dry_run = true;
        preview.path = vec![PathBuf::from(r"c:\Program Files\Chosen")];
        assert!(validate(&preview).is_ok());
    }
}

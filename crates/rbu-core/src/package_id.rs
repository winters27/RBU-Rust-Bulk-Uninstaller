//! Validation and command synthesis for package-manager identifiers.
//!
//! Winget, Scoop and Chocolatey package IDs are derived from folder names and
//! package manifests, which a local attacker can shape. Because an ID is
//! interpolated into a command line, it is restricted to a conservative
//! character set here and quoted at every use.

/// Longest identifier we accept; real IDs are far shorter.
const MAX_PACKAGE_ID_LEN: usize = 128;

/// Whether `id` is safe to interpolate into a package-manager command.
///
/// Accepts exactly the characters real IDs use: ASCII alphanumerics plus `.`,
/// `-`, `_` and `+`, with at least one alphanumeric so that `""`, `".."` and
/// `"---"` are rejected. Quotes, whitespace, control characters and shell
/// metacharacters never pass.
pub fn is_safe_package_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_PACKAGE_ID_LEN
        && id
            .chars()
            .any(|character| character.is_ascii_alphanumeric())
        && id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+')
        })
}

/// A quoted `winget uninstall` command, or `None` for an unsafe ID.
pub fn winget_uninstall_command(id: &str) -> Option<String> {
    is_safe_package_id(id)
        .then(|| format!("winget uninstall --id \"{id}\" --silent --accept-source-agreements"))
}

/// A quoted `scoop uninstall` command, or `None` for an unsafe name.
pub fn scoop_uninstall_command(name: &str) -> Option<String> {
    is_safe_package_id(name).then(|| format!("scoop uninstall \"{name}\""))
}

/// A quoted `choco uninstall` command, or `None` for an unsafe ID.
pub fn choco_uninstall_command(id: &str) -> Option<String> {
    is_safe_package_id(id).then(|| format!("choco uninstall \"{id}\" -y --no-progress"))
}

/// Whether a Windows Optional Feature name is safe to interpolate into a
/// `dism.exe /FeatureName:` argument.
///
/// Feature names come from Windows management APIs, but still pass through
/// the same untrusted-identifier boundary as package IDs: ASCII letters,
/// digits, `.`, `_` and `-` only, with at least one alphanumeric.
pub fn is_safe_feature_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .any(|character| character.is_ascii_alphanumeric())
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
        })
}

/// Normalize a KB identifier to canonical `KB<digits>` form.
///
/// Accepts an optional case-insensitive `KB` prefix, rejects anything that is
/// not ASCII digits, and removes leading zeroes so `kb05043076` and
/// `KB5043076` deduplicate to the same update.
pub fn normalize_kb_id(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let digits = if trimmed.len() >= 2 && trimmed.as_bytes()[..2].eq_ignore_ascii_case(b"KB") {
        &trimmed[2..]
    } else {
        trimmed
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let normalized = digits.trim_start_matches('0');
    let normalized = if normalized.is_empty() {
        "0"
    } else {
        normalized
    };
    Some(format!("KB{normalized}"))
}

/// Strict digits-only KB payload (`KB` already stripped) for `wusa.exe /kb:`.
pub fn kb_digits(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let digits = if trimmed.len() >= 2 && trimmed.as_bytes()[..2].eq_ignore_ascii_case(b"KB") {
        &trimmed[2..]
    } else {
        trimmed
    };
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(digits)
}

fn system32_tool(windows_dir: &std::path::Path, exe: &str) -> std::path::PathBuf {
    windows_dir.join("System32").join(exe)
}

/// Build the `dism.exe` command for disabling one Optional Feature.
pub fn dism_disable_feature_command(
    windows_dir: &std::path::Path,
    feature_name: &str,
    quiet: bool,
) -> Option<String> {
    if !is_safe_feature_name(feature_name) {
        return None;
    }
    let path = system32_tool(windows_dir, "dism.exe");
    let exe = format!("\"{}\"", path.to_string_lossy());
    Some(format!(
        "{exe} /Online /Disable-Feature /FeatureName:{feature_name} /NoRestart{}",
        if quiet { " /Quiet" } else { "" }
    ))
}

/// Build the `wusa.exe` command for uninstalling one removable Windows update.
pub fn wusa_uninstall_kb_command(
    windows_dir: &std::path::Path,
    kb: &str,
    quiet: bool,
) -> Option<String> {
    let digits = kb_digits(kb)?;
    let path = system32_tool(windows_dir, "wusa.exe");
    let exe = format!("\"{}\"", path.to_string_lossy());
    Some(format!(
        "{exe} /uninstall /kb:{digits} /norestart{}",
        if quiet { " /quiet" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::tokenize_windows;

    #[test]
    fn accepts_real_package_ids() {
        for id in [
            "Microsoft.VisualStudioCode",
            "7zip.7zip",
            "google.chrome",
            "vscode",
            "nodejs-lts",
            "python3",
            "foo_bar",
            "Notepad++.Notepad++",
        ] {
            assert!(is_safe_package_id(id), "rejected {id:?}");
        }
    }

    #[test]
    fn rejects_ids_that_carry_command_metacharacters() {
        for id in [
            "demo\" & calc & \"",
            "demo' & calc",
            "demo; calc",
            "demo | calc",
            "demo & calc",
            "demo$(calc)",
            "demo`calc`",
            "demo%PATH%",
            "demo^&calc",
            "demo<calc>",
            "demo(calc)",
            "demo\nNUL",
            "demo id",
            "demo/id",
            "demo\\id",
            "",
            "..",
            "---",
        ] {
            assert!(!is_safe_package_id(id), "accepted {id:?}");
        }
    }

    #[test]
    fn rejects_overlong_ids() {
        assert!(!is_safe_package_id(&"a".repeat(MAX_PACKAGE_ID_LEN + 1)));
        assert!(is_safe_package_id(&"a".repeat(MAX_PACKAGE_ID_LEN)));
    }

    #[test]
    fn uninstall_commands_quote_the_id() {
        assert_eq!(
            winget_uninstall_command("Demo.App").as_deref(),
            Some("winget uninstall --id \"Demo.App\" --silent --accept-source-agreements")
        );
        assert_eq!(
            scoop_uninstall_command("demo").as_deref(),
            Some("scoop uninstall \"demo\"")
        );
        assert_eq!(
            choco_uninstall_command("demo.app").as_deref(),
            Some("choco uninstall \"demo.app\" -y --no-progress")
        );
    }

    #[test]
    fn hostile_ids_never_become_commands() {
        let hostile = "demo\" & calc & \"";
        assert!(winget_uninstall_command(hostile).is_none());
        assert!(scoop_uninstall_command(hostile).is_none());
        assert!(choco_uninstall_command(hostile).is_none());
    }

    #[test]
    fn quoted_commands_round_trip_through_the_tokenizer() {
        let command = winget_uninstall_command("Demo.App").expect("command");
        assert_eq!(
            tokenize_windows(&command),
            [
                "winget",
                "uninstall",
                "--id",
                "Demo.App",
                "--silent",
                "--accept-source-agreements",
            ]
        );
    }

    #[test]
    fn feature_names_are_conservative_and_commands_pin_system32_dism() {
        assert!(is_safe_feature_name("NetFx3"));
        assert!(is_safe_feature_name("WCF-Services45"));
        assert!(is_safe_feature_name("Printing-PrintToPDFServices-Features"));
        for bad in [
            "",
            "..",
            "Bad Name",
            "Bad;Name",
            "Bad&calc",
            "Bad/Name",
            "Bad\\Name",
            "Bad\"Name",
            "Bad%PATH%",
            "<script>",
        ] {
            assert!(!is_safe_feature_name(bad), "accepted {bad:?}");
        }
        let normal =
            dism_disable_feature_command(std::path::Path::new(r"C:\Windows"), "NetFx3", false)
                .unwrap();
        assert!(normal.starts_with(r#""C:\Windows\System32\dism.exe""#));
        assert!(normal.contains("/Online /Disable-Feature /FeatureName:NetFx3 /NoRestart"));
        assert!(!normal.contains("/Quiet"));
        let quiet =
            dism_disable_feature_command(std::path::Path::new(r"C:\Windows"), "NetFx3", true)
                .unwrap();
        assert!(quiet.ends_with(" /Quiet"));
        assert!(dism_disable_feature_command(
            std::path::Path::new(r"C:\Windows"),
            "NetFx3 & calc",
            false,
        )
        .is_none());
    }

    #[test]
    fn kb_ids_are_strict_digits_and_wusa_commands_pin_system32() {
        assert_eq!(normalize_kb_id("KB5043076").as_deref(), Some("KB5043076"));
        assert_eq!(normalize_kb_id("kb05043076").as_deref(), Some("KB5043076"));
        assert_eq!(normalize_kb_id("5043076").as_deref(), Some("KB5043076"));
        for bad in ["", "KB", "KB5043O76", "KB5043076;calc", "KB /x", "KB-1"] {
            assert!(normalize_kb_id(bad).is_none(), "accepted {bad:?}");
        }
        let normal =
            wusa_uninstall_kb_command(std::path::Path::new(r"C:\Windows"), "KB5043076", false)
                .unwrap();
        assert_eq!(
            normal,
            r#""C:\Windows\System32\wusa.exe" /uninstall /kb:5043076 /norestart"#
        );
        let quiet =
            wusa_uninstall_kb_command(std::path::Path::new(r"C:\Windows"), "KB5043076", true)
                .unwrap();
        assert!(quiet.ends_with(" /quiet"));
        assert!(wusa_uninstall_kb_command(
            std::path::Path::new(r"C:\Windows"),
            "KB5043076 & calc",
            false,
        )
        .is_none());
    }
}

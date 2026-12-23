//! Strict, read-only importer for Bulk Crap Uninstaller `.bcul` lists.
//!
//! `.bcul` files are untrusted input. This module never reads, stores or
//! exposes command/script fields such as `UninstallString`. It only extracts
//! safe identity/matching fields and matches them against RBU's discovered
//! catalog. RBU continues to use its own freshly discovered uninstall
//! commands, and existing protected-app/Windows-component guards stay in
//! place downstream.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::model::AppEntry;

/// Maximum accepted `.bcul` size, matching the preset/list import ceiling.
pub const MAX_BCUL_BYTES: usize = 5 * 1024 * 1024;
/// Maximum nested XML element depth.
pub const MAX_BCUL_DEPTH: usize = 64;
/// Maximum number of `<Filter>` rules.
pub const MAX_BCUL_FILTERS: usize = 4096;
/// Maximum number of plain app-name/key entries.
pub const MAX_BCUL_ENTRIES: usize = 4096;
const MAX_BCUL_ELEMENTS: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BculIgnoredRule {
    pub rule: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BculImportResult {
    /// Discovered app ids matched by safe include rules, in catalog order and
    /// deduplicated.
    pub matched_ids: Vec<String>,
    /// Human-readable safe rules that matched no installed app.
    pub unmatched_rules: Vec<String>,
    /// Unsupported or command-targeting rules/fields that were skipped.
    pub ignored_rules: Vec<BculIgnoredRule>,
}

impl BculImportResult {
    pub fn ignored_count(&self) -> usize {
        self.ignored_rules.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetField {
    DisplayName,
    Publisher,
    RegistryKeyName,
    Version,
    InstallLocation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Equals,
    Contains,
    StartsWith,
    EndsWith,
}

#[derive(Debug, Clone)]
struct SafeRule {
    label: String,
    target: TargetField,
    method: Method,
    text: String,
    case_sensitive: bool,
    exclude: bool,
}

#[derive(Debug, Default)]
struct ParsedBcul {
    rules: Vec<SafeRule>,
    plain_entries: Vec<String>,
    unmatched_ignored: Vec<BculIgnoredRule>,
    filter_count: usize,
    entry_count: usize,
}

#[derive(Debug, Default)]
struct FilterDraft {
    name: String,
    exclude: bool,
    case_sensitive: bool,
    target: Option<String>,
    method: Option<String>,
    text: Option<String>,
    unsafe_fields: Vec<String>,
}

/// Parse and match a `.bcul` list against the discovered catalog.
///
/// The input is bounded, UTF-8 (optional BOM), and must contain an
/// `<UninstallList>` root. Command/script fields are discarded without
/// storing their text and are reported in [`BculImportResult::ignored_rules`].
pub fn import_bcul(input: &[u8], apps: &[AppEntry]) -> Result<BculImportResult, String> {
    if input.len() > MAX_BCUL_BYTES {
        return Err(format!(
            ".bcul file is too large ({} bytes); maximum is {MAX_BCUL_BYTES} bytes",
            input.len()
        ));
    }
    let text =
        std::str::from_utf8(input).map_err(|_| "Invalid .bcul XML: not valid UTF-8".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text
        .chars()
        .any(|ch| ch == '\0' || (ch < ' ' && !matches!(ch, '\t' | '\n' | '\r')))
    {
        return Err("Invalid .bcul XML: control character not allowed".to_string());
    }
    let parsed = XmlParser {
        src: text,
        pos: 0,
        elements: 0,
    }
    .parse_document()?;
    Ok(resolve_rules(parsed, apps))
}

fn resolve_rules(parsed: ParsedBcul, apps: &[AppEntry]) -> BculImportResult {
    let mut include = vec![false; apps.len()];
    let mut exclude = vec![false; apps.len()];
    let mut unmatched_rules = Vec::new();
    let ignored_rules = parsed.unmatched_ignored;

    for rule in parsed.rules {
        let mut matched_any = false;
        for (index, app) in apps.iter().enumerate() {
            if rule_matches(&rule, app) {
                matched_any = true;
                if rule.exclude {
                    exclude[index] = true;
                } else {
                    include[index] = true;
                }
            }
        }
        if !matched_any {
            unmatched_rules.push(rule.label.clone());
        }
    }

    // Plain app-name/key entries are safe identity include rules.
    for entry in parsed.plain_entries {
        let mut matched_any = false;
        for (index, app) in apps.iter().enumerate() {
            if app.id.trim().eq_ignore_ascii_case(&entry)
                || compact(&app.display_name) == compact(&entry)
            {
                matched_any = true;
                include[index] = true;
            }
        }
        if !matched_any {
            unmatched_rules.push(entry);
        }
    }

    let mut seen = HashSet::new();
    let mut matched_ids = Vec::new();
    for (index, app) in apps.iter().enumerate() {
        if include[index] && !exclude[index] && seen.insert(app.id.to_ascii_lowercase()) {
            matched_ids.push(app.id.clone());
        }
    }
    BculImportResult {
        matched_ids,
        unmatched_rules,
        ignored_rules,
    }
}

fn compact(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn canonical_ident(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

fn is_unsafe_field(name: &str) -> bool {
    let normalized = canonical_ident(name);
    matches!(
        normalized.as_str(),
        "uninstallstring"
            | "quietuninstallstring"
            | "modifypath"
            | "command"
            | "commands"
            | "script"
            | "scripts"
            | "hook"
            | "hooks"
            | "prehook"
            | "posthook"
            | "preuninstallcommand"
            | "postuninstallcommand"
            | "preuninstallscript"
            | "postuninstallscript"
            | "uninstallcommand"
            | "uninstallerexecutable"
            | "uninstallerpath"
            | "uninstaller"
            | "launchcommand"
            | "installcommand"
            | "quietuninstallcommand"
    ) || normalized.contains("uninstallstring")
        || normalized.contains("modifypath")
        || normalized.ends_with("command")
        || normalized.ends_with("script")
        || normalized.ends_with("hook")
}

fn classify_target(target: &str) -> Option<TargetField> {
    match canonical_ident(target).as_str() {
        "displayname" | "rawdisplayname" | "displaynametrimmed" => Some(TargetField::DisplayName),
        "publisher" | "rawpublisher" => Some(TargetField::Publisher),
        "registrykeyname" | "staticname" | "ratingid" | "registrykey" => {
            Some(TargetField::RegistryKeyName)
        }
        "displayversion" | "version" => Some(TargetField::Version),
        "installlocation" | "installpath" => Some(TargetField::InstallLocation),
        _ => None,
    }
}

fn classify_method(method: &str) -> Option<Method> {
    match canonical_ident(method).as_str() {
        "equals" | "equal" | "equalsignorecase" => Some(Method::Equals),
        "contains" => Some(Method::Contains),
        "startswith" => Some(Method::StartsWith),
        "endswith" => Some(Method::EndsWith),
        _ => None,
    }
}

fn rule_matches(rule: &SafeRule, app: &AppEntry) -> bool {
    let check = |actual: &str| text_matches(actual, &rule.text, rule.method, rule.case_sensitive);
    match rule.target {
        TargetField::DisplayName => check(&app.display_name),
        TargetField::Publisher => app.publisher.as_deref().is_some_and(check),
        TargetField::RegistryKeyName => {
            check(&app.id)
                || app.registry_key.as_ref().is_some_and(|key| {
                    check(&key.path) || key.path.rsplit('\\').next().is_some_and(check)
                })
        }
        TargetField::Version => app.version.as_deref().is_some_and(check),
        TargetField::InstallLocation => app
            .install_location
            .as_ref()
            .map(|path| path.to_string_lossy())
            .is_some_and(|path| check(&path)),
    }
}

fn text_matches(actual: &str, pattern: &str, method: Method, case_sensitive: bool) -> bool {
    let actual = actual.trim();
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    let (actual, pattern) = if case_sensitive {
        (actual.to_string(), pattern.to_string())
    } else {
        (actual.to_lowercase(), pattern.to_lowercase())
    };
    match method {
        Method::Equals => actual == pattern,
        Method::Contains => actual.contains(&pattern),
        Method::StartsWith => actual.starts_with(&pattern),
        Method::EndsWith => actual.ends_with(&pattern),
    }
}

fn display_rule_label(
    name: &str,
    target: Option<&str>,
    method: Option<&str>,
    text: Option<&str>,
) -> String {
    let name = name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    format!(
        "{} {} \"{}\"",
        target.unwrap_or("?").trim(),
        method.unwrap_or("?").trim(),
        text.unwrap_or("").trim()
    )
}

fn record_ignored(doc: &mut ParsedBcul, rule: String, reason: String) {
    doc.unmatched_ignored.push(BculIgnoredRule { rule, reason });
}

fn ignored_field_reason(field: &str) -> String {
    format!(
        "{field} field ignored for safety; .bcul commands/scripts are never read, stored, or executed"
    )
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
    elements: usize,
}

enum Markup {
    Start { name: String, self_closing: bool },
    End(String),
    Text(String),
}

impl<'a> XmlParser<'a> {
    fn bytes(&self) -> &'a [u8] {
        self.src.as_bytes()
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn starts_with(&self, needle: &str) -> bool {
        self.src[self.pos..].starts_with(needle)
    }

    fn error(&self, message: impl AsRef<str>) -> String {
        format!(
            "Invalid .bcul XML at byte {}: {}",
            self.pos,
            message.as_ref()
        )
    }

    fn skip_ws(&mut self) {
        while let Some(byte) = self.bytes().get(self.pos) {
            if byte.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn skip_comment(&mut self) -> Result<(), String> {
        self.pos += 4; // <!--
        let end = self.src[self.pos..]
            .find("-->")
            .ok_or_else(|| self.error("unterminated XML comment"))?;
        self.pos += end + 3;
        Ok(())
    }

    fn skip_pi(&mut self) -> Result<(), String> {
        self.pos += 2; // <?
        let end = self.src[self.pos..]
            .find("?>")
            .ok_or_else(|| self.error("unterminated processing instruction"))?;
        self.pos += end + 2;
        Ok(())
    }

    fn declaration_error(&self) -> String {
        let probe: String = self.src[self.pos..]
            .chars()
            .take(24)
            .collect::<String>()
            .to_ascii_lowercase();
        if probe.starts_with("<!doctype") {
            self.error("DOCTYPE declarations are not allowed in .bcul files")
        } else if probe.starts_with("<!entity") {
            self.error("ENTITY declarations are not allowed in .bcul files")
        } else {
            self.error(
                "XML declarations other than comments/processing instructions are not allowed",
            )
        }
    }

    fn skip_prolog(&mut self) -> Result<(), String> {
        loop {
            self.skip_ws();
            if self.starts_with("<!--") {
                self.skip_comment()?;
            } else if self.starts_with("<?") {
                self.skip_pi()?;
            } else if self.starts_with("<!") {
                return Err(self.declaration_error());
            } else {
                return Ok(());
            }
        }
    }

    fn skip_epilog(&mut self) -> Result<(), String> {
        loop {
            self.skip_ws();
            if self.eof() {
                return Ok(());
            }
            if self.starts_with("<!--") {
                self.skip_comment()?;
            } else if self.starts_with("<?") {
                self.skip_pi()?;
            } else if self.starts_with("<!") {
                return Err(self.declaration_error());
            } else {
                return Err(self.error("unexpected content after </UninstallList>"));
            }
        }
    }

    fn read_name(&mut self) -> Result<String, String> {
        let start = self.pos;
        let bytes = self.bytes();
        while let Some(byte) = bytes.get(self.pos) {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'-' | b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.error("expected an XML element name"));
        }
        let name = &self.src[start..self.pos];
        let first = name.as_bytes()[0];
        if !(first.is_ascii_alphabetic() || first == b'_' || first == b':') {
            return Err(self.error("invalid XML element name"));
        }
        Ok(name.to_string())
    }

    fn read_start_tag(&mut self) -> Result<(String, bool), String> {
        if !self.starts_with("<") || self.starts_with("</") {
            return Err(self.error("expected a start tag"));
        }
        self.pos += 1;
        let name = self.read_name()?;
        self.elements += 1;
        if self.elements > MAX_BCUL_ELEMENTS {
            return Err(self.error("XML element count exceeds limit"));
        }
        let self_closing = self.skip_attributes_and_close()?;
        Ok((name, self_closing))
    }

    fn skip_attributes_and_close(&mut self) -> Result<bool, String> {
        loop {
            let Some(byte) = self.bytes().get(self.pos).copied() else {
                return Err(self.error("unterminated start tag"));
            };
            match byte {
                b'>' => {
                    self.pos += 1;
                    return Ok(false);
                }
                b'/' if self.bytes().get(self.pos + 1) == Some(&b'>') => {
                    self.pos += 2;
                    return Ok(true);
                }
                b'"' | b'\'' => {
                    let quote = byte;
                    self.pos += 1;
                    while self
                        .bytes()
                        .get(self.pos)
                        .is_some_and(|current| *current != quote)
                    {
                        self.pos += 1;
                    }
                    if self.eof() {
                        return Err(self.error("unterminated attribute value"));
                    }
                    self.pos += 1;
                }
                b'<' => return Err(self.error("unexpected '<' inside a start tag")),
                _ => self.pos += 1,
            }
        }
    }

    fn read_end_tag(&mut self) -> Result<String, String> {
        if !self.starts_with("</") {
            return Err(self.error("expected an end tag"));
        }
        self.pos += 2;
        let name = self.read_name()?;
        self.skip_ws();
        if self.bytes().get(self.pos) != Some(&b'>') {
            return Err(self.error("malformed end tag"));
        }
        self.pos += 1;
        Ok(name)
    }

    fn check_depth(&self, depth: usize) -> Result<(), String> {
        if depth > MAX_BCUL_DEPTH {
            return Err(self.error(format!(
                "XML nesting exceeds maximum depth {MAX_BCUL_DEPTH}"
            )));
        }
        Ok(())
    }

    fn next_markup(&mut self) -> Result<Markup, String> {
        loop {
            if self.eof() {
                return Err(self.error("unexpected end of document"));
            }
            if self.bytes()[self.pos] == b'<' {
                if self.starts_with("<!--") {
                    self.skip_comment()?;
                    continue;
                }
                if self.starts_with("<?") {
                    self.skip_pi()?;
                    continue;
                }
                if self.starts_with("<!") {
                    return Err(self.declaration_error());
                }
                if self.starts_with("</") {
                    return Ok(Markup::End(self.read_end_tag()?));
                }
                let (name, self_closing) = self.read_start_tag()?;
                return Ok(Markup::Start { name, self_closing });
            }
            let start = self.pos;
            self.pos += 1;
            while self.bytes().get(self.pos).is_some_and(|byte| *byte != b'<') {
                self.pos += 1;
            }
            let decoded = decode_entities(&self.src[start..self.pos])?;
            if !decoded.is_empty() {
                return Ok(Markup::Text(decoded));
            }
        }
    }

    fn read_text_until_end(&mut self, name: &str) -> Result<String, String> {
        let rel = self.src[self.pos..]
            .find('<')
            .ok_or_else(|| self.error(format!("unterminated <{name}> element")))?;
        let end_markup = self.pos + rel;
        if !self.src[end_markup..].starts_with("</") {
            return Err(self.error(format!("nested markup is not allowed inside <{name}>")));
        }
        let text = decode_entities(&self.src[self.pos..end_markup])?;
        self.pos = end_markup;
        let end_name = self.read_end_tag()?;
        if !end_name.eq_ignore_ascii_case(name) {
            return Err(self.error(format!("mismatched end tag </{end_name}> for <{name}>")));
        }
        Ok(text)
    }

    fn parse_document(&mut self) -> Result<ParsedBcul, String> {
        self.skip_prolog()?;
        if self.eof() {
            return Err(self.error("missing <UninstallList> root element"));
        }
        if !self.starts_with("<") {
            return Err(self.error("expected <UninstallList> root element"));
        }
        let (root, self_closing) = self.read_start_tag()?;
        if !root.eq_ignore_ascii_case("UninstallList") {
            return Err(self.error(format!(
                "root element must be <UninstallList>, found <{root}>"
            )));
        }
        let mut doc = ParsedBcul::default();
        if !self_closing {
            self.parse_root_body(&root, 1, &mut doc)?;
        }
        self.skip_epilog()?;
        Ok(doc)
    }

    fn parse_root_body(
        &mut self,
        root_name: &str,
        depth: usize,
        doc: &mut ParsedBcul,
    ) -> Result<(), String> {
        loop {
            match self.next_markup()? {
                Markup::End(name) => {
                    if !name.eq_ignore_ascii_case(root_name) {
                        return Err(
                            self.error(format!("mismatched end tag </{name}> for <{root_name}>"))
                        );
                    }
                    return Ok(());
                }
                Markup::Text(text) => {
                    for line in text.lines() {
                        let line = line.trim();
                        if !line.is_empty() {
                            push_plain_entry(doc, line);
                        }
                    }
                }
                Markup::Start { name, self_closing } => {
                    if is_unsafe_field(&name) {
                        record_ignored(doc, name.clone(), ignored_field_reason(&name));
                        if !self_closing {
                            self.skip_element_body(&name, depth, doc, "")?;
                        }
                        continue;
                    }
                    let normalized = canonical_ident(&name);
                    match normalized.as_str() {
                        "filters" | "filterlist" => {
                            self.check_depth(depth + 1)?;
                            if !self_closing {
                                self.parse_filters(&name, depth + 1, doc)?;
                            }
                        }
                        "filter" | "filterrule" | "rule" => {
                            self.check_depth(depth + 1)?;
                            doc.filter_count += 1;
                            if doc.filter_count > MAX_BCUL_FILTERS {
                                return Err(self.error(format!(
                                    "filter count exceeds maximum {MAX_BCUL_FILTERS}"
                                )));
                            }
                            if !self_closing {
                                self.parse_filter(&name, depth + 1, doc)?;
                            } else {
                                record_ignored(
                                    doc,
                                    "<unnamed filter>".into(),
                                    "empty filter rule ignored".into(),
                                );
                            }
                        }
                        "apps"
                        | "applications"
                        | "applist"
                        | "uninstallentries"
                        | "applicationuninstallerentries"
                        | "entries"
                        | "items"
                        | "keys"
                        | "names"
                        | "ids"
                        | "appnames"
                        | "appkeys" => {
                            self.check_depth(depth + 1)?;
                            if !self_closing {
                                self.parse_plain_container(&name, depth + 1, doc)?;
                            }
                        }
                        "app"
                        | "application"
                        | "applicationuninstallerentry"
                        | "item"
                        | "entry"
                        | "name"
                        | "id"
                        | "key"
                        | "appname"
                        | "appkey" => {
                            self.check_depth(depth + 1)?;
                            if !self_closing {
                                self.parse_plain_entry(&name, depth + 1, doc)?;
                            }
                        }
                        _ => {
                            if !self_closing {
                                self.skip_element_body(&name, depth, doc, "")?;
                            }
                        }
                    }
                }
            }
        }
    }

    fn parse_filters(
        &mut self,
        container_name: &str,
        depth: usize,
        doc: &mut ParsedBcul,
    ) -> Result<(), String> {
        loop {
            match self.next_markup()? {
                Markup::End(name) => {
                    if !name.eq_ignore_ascii_case(container_name) {
                        return Err(self.error(format!(
                            "mismatched end tag </{name}> for <{container_name}>"
                        )));
                    }
                    return Ok(());
                }
                Markup::Text(_) => {}
                Markup::Start { name, self_closing } => {
                    if is_unsafe_field(&name) {
                        record_ignored(doc, name.clone(), ignored_field_reason(&name));
                        if !self_closing {
                            self.skip_element_body(&name, depth, doc, "")?;
                        }
                        continue;
                    }
                    match canonical_ident(&name).as_str() {
                        "filter" | "filterrule" | "rule" => {
                            self.check_depth(depth + 1)?;
                            doc.filter_count += 1;
                            if doc.filter_count > MAX_BCUL_FILTERS {
                                return Err(self.error(format!(
                                    "filter count exceeds maximum {MAX_BCUL_FILTERS}"
                                )));
                            }
                            if !self_closing {
                                self.parse_filter(&name, depth + 1, doc)?;
                            } else {
                                record_ignored(
                                    doc,
                                    "<unnamed filter>".into(),
                                    "empty filter rule ignored".into(),
                                );
                            }
                        }
                        _ => {
                            if !self_closing {
                                self.skip_element_body(&name, depth, doc, "")?;
                            }
                        }
                    }
                }
            }
        }
    }

    fn parse_filter(
        &mut self,
        filter_tag: &str,
        depth: usize,
        doc: &mut ParsedBcul,
    ) -> Result<(), String> {
        let mut draft = FilterDraft::default();
        loop {
            match self.next_markup()? {
                Markup::End(name) => {
                    if !name.eq_ignore_ascii_case(filter_tag) {
                        return Err(
                            self.error(format!("mismatched end tag </{name}> for <{filter_tag}>"))
                        );
                    }
                    break;
                }
                Markup::Text(_) => {}
                Markup::Start { name, self_closing } => {
                    if is_unsafe_field(&name) {
                        draft.unsafe_fields.push(name.clone());
                        if !self_closing {
                            self.skip_element_body(&name, depth, doc, &draft.name)?;
                        }
                        continue;
                    }
                    match canonical_ident(&name).as_str() {
                        "name" => {
                            draft.name = self.read_optional_trimmed(&name, self_closing)?;
                        }
                        "exclude" => {
                            let raw = self.read_optional_trimmed(&name, self_closing)?;
                            draft.exclude = parse_bool(&raw, "Exclude")?;
                        }
                        "casesensitive" | "ignorecase" => {
                            let raw = self.read_optional_trimmed(&name, self_closing)?;
                            let value = parse_bool(&raw, "CaseSensitive")?;
                            draft.case_sensitive = if canonical_ident(&name) == "ignorecase" {
                                !value
                            } else {
                                value
                            };
                        }
                        "comparisontargetid" | "targetid" | "target" => {
                            draft.target = Some(self.read_optional_trimmed(&name, self_closing)?);
                        }
                        "comparisonmethod" | "method" => {
                            draft.method = Some(self.read_optional_trimmed(&name, self_closing)?);
                        }
                        "filtertext" | "text" | "pattern" => {
                            draft.text = Some(self.read_optional_trimmed(&name, self_closing)?);
                        }
                        "comparisonsettings" | "settings" => {
                            self.check_depth(depth + 1)?;
                            if !self_closing {
                                self.parse_comparison_settings(&name, depth + 1, doc, &mut draft)?;
                            }
                        }
                        _ => {
                            if !self_closing {
                                self.skip_element_body(&name, depth, doc, &draft.name)?;
                            }
                        }
                    }
                }
            }
        }

        let target = draft
            .target
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let method = draft
            .method
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let text = draft
            .text
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let label = display_rule_label(&draft.name, target, method, text);

        for field in &draft.unsafe_fields {
            record_ignored(doc, label.clone(), ignored_field_reason(field));
        }

        let Some(target) = target else {
            record_ignored(
                doc,
                label,
                "incomplete filter rule ignored (missing comparison target)".into(),
            );
            return Ok(());
        };
        if is_unsafe_field(target) {
            record_ignored(
                doc,
                label,
                format!(
                    "{target} target skipped for safety; .bcul commands/scripts are never read or executed"
                ),
            );
            return Ok(());
        }
        let Some(target_field) = classify_target(target) else {
            record_ignored(
                doc,
                label,
                format!("unsupported comparison target {target} ignored"),
            );
            return Ok(());
        };
        let Some(method) = method else {
            record_ignored(
                doc,
                label,
                "incomplete filter rule ignored (missing comparison method)".into(),
            );
            return Ok(());
        };
        if canonical_ident(method) == "regex" {
            record_ignored(
                doc,
                label,
                "Regex comparison rules are unsupported by this build; rule ignored".into(),
            );
            return Ok(());
        }
        let Some(method) = classify_method(method) else {
            record_ignored(
                doc,
                label,
                format!("unsupported comparison method {method} ignored"),
            );
            return Ok(());
        };
        let Some(text) = text else {
            record_ignored(
                doc,
                label,
                "incomplete filter rule ignored (missing filter text)".into(),
            );
            return Ok(());
        };
        doc.rules.push(SafeRule {
            label,
            target: target_field,
            method,
            text: text.to_string(),
            case_sensitive: draft.case_sensitive,
            exclude: draft.exclude,
        });
        Ok(())
    }

    fn parse_comparison_settings(
        &mut self,
        settings_tag: &str,
        depth: usize,
        doc: &mut ParsedBcul,
        draft: &mut FilterDraft,
    ) -> Result<(), String> {
        loop {
            match self.next_markup()? {
                Markup::End(name) => {
                    if !name.eq_ignore_ascii_case(settings_tag) {
                        return Err(self
                            .error(format!("mismatched end tag </{name}> for <{settings_tag}>")));
                    }
                    return Ok(());
                }
                Markup::Text(_) => {}
                Markup::Start { name, self_closing } => {
                    if is_unsafe_field(&name) {
                        draft.unsafe_fields.push(name.clone());
                        if !self_closing {
                            self.skip_element_body(&name, depth, doc, &draft.name)?;
                        }
                        continue;
                    }
                    match canonical_ident(&name).as_str() {
                        "targetid" | "comparisontargetid" | "target" => {
                            draft.target = Some(self.read_optional_trimmed(&name, self_closing)?);
                        }
                        "comparisonmethod" | "method" => {
                            draft.method = Some(self.read_optional_trimmed(&name, self_closing)?);
                        }
                        "filtertext" | "text" | "pattern" => {
                            draft.text = Some(self.read_optional_trimmed(&name, self_closing)?);
                        }
                        "casesensitive" | "ignorecase" => {
                            let raw = self.read_optional_trimmed(&name, self_closing)?;
                            let value = parse_bool(&raw, "CaseSensitive")?;
                            draft.case_sensitive = if canonical_ident(&name) == "ignorecase" {
                                !value
                            } else {
                                value
                            };
                        }
                        _ => {
                            if !self_closing {
                                self.skip_element_body(&name, depth, doc, &draft.name)?;
                            }
                        }
                    }
                }
            }
        }
    }

    fn read_optional_trimmed(&mut self, name: &str, self_closing: bool) -> Result<String, String> {
        if self_closing {
            return Ok(String::new());
        }
        Ok(self.read_text_until_end(name)?.trim().to_string())
    }

    fn parse_plain_container(
        &mut self,
        container_name: &str,
        depth: usize,
        doc: &mut ParsedBcul,
    ) -> Result<(), String> {
        loop {
            match self.next_markup()? {
                Markup::End(name) => {
                    if !name.eq_ignore_ascii_case(container_name) {
                        return Err(self.error(format!(
                            "mismatched end tag </{name}> for <{container_name}>"
                        )));
                    }
                    return Ok(());
                }
                Markup::Text(text) => {
                    for line in text.lines() {
                        let line = line.trim();
                        if !line.is_empty() {
                            push_plain_entry(doc, line);
                        }
                    }
                }
                Markup::Start { name, self_closing } => {
                    if is_unsafe_field(&name) {
                        record_ignored(doc, name.clone(), ignored_field_reason(&name));
                        if !self_closing {
                            self.skip_element_body(&name, depth, doc, "")?;
                        }
                        continue;
                    }
                    self.check_depth(depth + 1)?;
                    if !self_closing {
                        self.parse_plain_entry(&name, depth + 1, doc)?;
                    }
                }
            }
        }
    }

    fn parse_plain_entry(
        &mut self,
        entry_tag: &str,
        depth: usize,
        doc: &mut ParsedBcul,
    ) -> Result<(), String> {
        let mut direct_text = String::new();
        let mut child_entries = 0usize;
        loop {
            match self.next_markup()? {
                Markup::End(name) => {
                    if !name.eq_ignore_ascii_case(entry_tag) {
                        return Err(
                            self.error(format!("mismatched end tag </{name}> for <{entry_tag}>"))
                        );
                    }
                    break;
                }
                Markup::Text(text) => direct_text.push_str(&text),
                Markup::Start { name, self_closing } => {
                    if is_unsafe_field(&name) {
                        record_ignored(doc, name.clone(), ignored_field_reason(&name));
                        if !self_closing {
                            self.skip_element_body(&name, depth, doc, "")?;
                        }
                        continue;
                    }
                    match canonical_ident(&name).as_str() {
                        "name" | "appname" | "appkey" | "displayname" | "rawdisplayname" | "id"
                        | "key" | "registrykeyname" | "staticname" | "ratingid" => {
                            let value = self.read_optional_trimmed(&name, self_closing)?;
                            if !value.is_empty() {
                                push_plain_entry(doc, &value);
                                child_entries += 1;
                            }
                        }
                        _ => {
                            if !self_closing {
                                self.check_depth(depth + 1)?;
                                self.skip_element_body(&name, depth, doc, "")?;
                            }
                        }
                    }
                }
            }
        }
        if child_entries == 0 {
            for line in direct_text.lines() {
                let line = line.trim();
                if !line.is_empty() {
                    push_plain_entry(doc, line);
                }
            }
        }
        Ok(())
    }

    /// Skip an element body without storing any text. Command-like nested
    /// elements are still noted (name only) for diagnostics.
    fn skip_element_body(
        &mut self,
        element_name: &str,
        parent_depth: usize,
        doc: &mut ParsedBcul,
        label: &str,
    ) -> Result<(), String> {
        let mut stack = vec![element_name.to_string()];
        loop {
            if self.eof() {
                return Err(self.error(format!("unterminated <{element_name}> element")));
            }
            if self.bytes()[self.pos] != b'<' {
                self.pos += 1;
                while self.bytes().get(self.pos).is_some_and(|byte| *byte != b'<') {
                    self.pos += 1;
                }
                continue;
            }
            if self.starts_with("<!--") {
                self.skip_comment()?;
                continue;
            }
            if self.starts_with("<?") {
                self.skip_pi()?;
                continue;
            }
            if self.starts_with("<!") {
                return Err(self.declaration_error());
            }
            if self.starts_with("</") {
                let name = self.read_end_tag()?;
                let expected = stack.pop().unwrap_or_default();
                if !name.eq_ignore_ascii_case(&expected) {
                    return Err(
                        self.error(format!("mismatched end tag </{name}> for <{expected}>"))
                    );
                }
                if stack.is_empty() {
                    return Ok(());
                }
                continue;
            }
            let (name, self_closing) = self.read_start_tag()?;
            if is_unsafe_field(&name) {
                let rule = if label.trim().is_empty() {
                    name.clone()
                } else {
                    label.trim().to_string()
                };
                record_ignored(doc, rule, ignored_field_reason(&name));
            }
            if !self_closing {
                stack.push(name);
                self.check_depth(parent_depth + stack.len())?;
            }
        }
    }
}

fn parse_bool(raw: &str, field: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        other => Err(format!(
            "Invalid .bcul XML: <{field}> must be true or false, found {other:?}"
        )),
    }
}

fn push_plain_entry(doc: &mut ParsedBcul, value: &str) {
    let value = value.trim().trim_start_matches('\u{feff}').trim();
    if value.is_empty() {
        return;
    }
    doc.entry_count += 1;
    if doc.entry_count <= MAX_BCUL_ENTRIES {
        doc.plain_entries.push(value.to_string());
    }
}

fn decode_entities(raw: &str) -> Result<String, String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index + 1..];
        let semi = after
            .find(';')
            .ok_or_else(|| "Invalid .bcul XML: unterminated entity reference".to_string())?;
        let entity = &after[..semi];
        if entity.is_empty() || entity.len() > 32 {
            return Err("Invalid .bcul XML: malformed entity reference".to_string());
        }
        let ch = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let value = u32::from_str_radix(&entity[2..], 16)
                    .map_err(|_| "Invalid .bcul XML: malformed numeric entity".to_string())?;
                char::from_u32(value)
                    .ok_or_else(|| "Invalid .bcul XML: invalid character reference".to_string())?
            }
            _ if entity.starts_with('#') => {
                let value = entity[1..]
                    .parse::<u32>()
                    .map_err(|_| "Invalid .bcul XML: malformed numeric entity".to_string())?;
                char::from_u32(value)
                    .ok_or_else(|| "Invalid .bcul XML: invalid character reference".to_string())?
            }
            _ => {
                return Err(format!(
                    "Invalid .bcul XML: unknown entity &{entity}; (DTD entities are not allowed)"
                ))
            }
        };
        if ch == '\0' || (ch < ' ' && !matches!(ch, '\t' | '\n' | '\r')) {
            return Err("Invalid .bcul XML: invalid character reference".to_string());
        }
        out.push(ch);
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AppSource;
    use std::path::PathBuf;

    fn app(id: &str, name: &str, publisher: &str, version: &str, location: &str) -> AppEntry {
        let mut app = AppEntry::new(id, name, AppSource::Registry);
        app.publisher = Some(publisher.into());
        app.version = Some(version.into());
        app.install_location = Some(PathBuf::from(location));
        app
    }

    fn apps() -> Vec<AppEntry> {
        vec![
            app(
                "adobe-reader",
                "Adobe Acrobat Reader",
                "Adobe Inc.",
                "24.1",
                r"C:\Program Files\Adobe\Reader",
            ),
            app(
                "contoso-tool",
                "Contoso Tool",
                "Contoso",
                "3.2",
                r"C:\Program Files\Contoso",
            ),
            app(
                "example-game",
                "Example Game",
                "Example Studio",
                "1.0",
                r"C:\Games\Example",
            ),
        ]
    }

    fn filter_xml(body: &str) -> String {
        format!("<UninstallList><Filters>{body}</Filters></UninstallList>")
    }

    fn simple_filter(name: &str, target: &str, method: &str, text: &str, exclude: bool) -> String {
        format!(
            "<Filter><Name>{name}</Name><Exclude>{exclude}</Exclude><ComparisonTargetId>{target}</ComparisonTargetId><ComparisonMethod>{method}</ComparisonMethod><FilterText>{text}</FilterText></Filter>"
        )
    }

    #[test]
    fn valid_bcul_with_bom_and_safe_targets_matches_case_insensitively() {
        let xml = format!(
            "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?><UninstallList><Filters>{}{}{}{}{}</Filters></UninstallList>",
            simple_filter("display", "DisplayName", "Equals", "adobe acrobat reader", false),
            simple_filter("publisher", "Publisher", "Contains", "example studio", false),
            simple_filter("key", "RegistryKeyName", "StartsWith", "contoso", false),
            simple_filter("ends", "RawDisplayName", "EndsWith", "GAME", false),
            simple_filter("version", "DisplayVersion", "Equals", "24.1", false),
        );
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(
            result.matched_ids,
            vec!["adobe-reader", "contoso-tool", "example-game"]
        );
        assert!(result.unmatched_rules.is_empty());
        assert!(result.ignored_rules.is_empty());
    }

    #[test]
    fn nested_comparison_settings_and_install_location_are_supported() {
        let xml = filter_xml(
            "<Filter><Name>location</Name><ComparisonSettings><TargetId>InstallLocation</TargetId><ComparisonMethod>Contains</ComparisonMethod><FilterText>Games\\Example</FilterText><CaseSensitive>true</CaseSensitive></ComparisonSettings></Filter>",
        );
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(result.matched_ids, vec!["example-game"]);

        let case_mismatch = filter_xml(
            "<Filter><Name>case</Name><ComparisonSettings><TargetId>DisplayName</TargetId><ComparisonMethod>StartsWith</ComparisonMethod><FilterText>adobe</FilterText><CaseSensitive>true</CaseSensitive></ComparisonSettings></Filter>",
        );
        let result = import_bcul(case_mismatch.as_bytes(), &apps()).unwrap();
        assert!(result.matched_ids.is_empty());
        assert_eq!(result.unmatched_rules, vec!["case"]);
    }

    #[test]
    fn exclude_true_removes_previously_matched_apps() {
        let xml = filter_xml(&format!(
            "{}{}",
            simple_filter("all adobe", "Publisher", "Contains", "Adobe", false),
            simple_filter("exclude tool", "DisplayName", "Contains", "Tool", true),
        ));
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(result.matched_ids, vec!["adobe-reader"]);

        // An exclusion wins even when it appears before the include rule.
        let xml = filter_xml(&format!(
            "{}{}",
            simple_filter("exclude tool", "DisplayName", "Contains", "Tool", true),
            simple_filter("all", "DisplayName", "Contains", "o", false),
        ));
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert!(!result.matched_ids.iter().any(|id| id == "contoso-tool"));
    }

    #[test]
    fn safe_command_like_rules_and_fields_are_ignored_and_reported() {
        let xml = filter_xml(&format!(
            "{}{}<Filter><Name>embedded</Name><ComparisonTargetId>DisplayName</ComparisonTargetId><ComparisonMethod>Equals</ComparisonMethod><FilterText>Contoso Tool</FilterText><UninstallString>calc.exe /c evil</UninstallString><QuietUninstallString>cmd.exe</QuietUninstallString><Script>powershell -enc AAA</Script></Filter>",
            simple_filter("unsafe target", "UninstallString", "Contains", "evil", false),
            simple_filter("unsafe quiet target", "QuietUninstallString", "Contains", "cmd", false),
        ));
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(result.matched_ids, vec!["contoso-tool"]);
        assert_eq!(result.unmatched_rules, Vec::<String>::new());
        let ignored = result.ignored_count();
        assert!(ignored >= 4, "ignored: {:?}", result.ignored_rules);
        assert!(result.ignored_rules.iter().any(|rule| rule
            .reason
            .contains("UninstallString target skipped for safety")));
        assert!(result.ignored_rules.iter().any(|rule| rule
            .reason
            .contains("QuietUninstallString target skipped for safety")));
        let debug = format!("{:?}", result);
        assert!(!debug.contains("calc.exe"));
        assert!(!debug.contains("evil"));
        assert!(!debug.contains("powershell"));
    }

    #[test]
    fn doctype_and_entity_payloads_are_rejected() {
        for payload in [
            "<!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]><UninstallList/>",
            "<?xml version=\"1.0\"?><!DOCTYPE UninstallList><UninstallList/>",
            "<UninstallList><!ENTITY lol \"lol\"></UninstallList>",
            "<?xml version=\"1.0\"?><!ENTITY xxe SYSTEM \"http://example.invalid\"><UninstallList/>",
        ] {
            let error = import_bcul(payload.as_bytes(), &apps()).unwrap_err();
            assert!(
                error.contains("DOCTYPE") || error.contains("ENTITY") || error.contains("not allowed"),
                "unexpected error: {error}"
            );
        }
    }

    #[test]
    fn oversized_and_deeply_nested_inputs_are_rejected() {
        let oversized = vec![b' '; MAX_BCUL_BYTES + 1];
        let error = import_bcul(&oversized, &apps()).unwrap_err();
        assert!(error.contains("too large"));

        let mut xml = String::from("<UninstallList><Applications>");
        for _ in 0..=(MAX_BCUL_DEPTH + 5) {
            xml.push_str("<Wrapper>");
        }
        xml.push('x');
        for _ in 0..=(MAX_BCUL_DEPTH + 5) {
            xml.push_str("</Wrapper>");
        }
        xml.push_str("</Applications></UninstallList>");
        let error = import_bcul(xml.as_bytes(), &apps()).unwrap_err();
        assert!(error.contains("depth"), "unexpected error: {error}");
    }

    #[test]
    fn malformed_xml_returns_clean_errors_without_panicking() {
        for payload in [
            "",
            "<UninstallList",
            "<UninstallList><Filters></UninstallList>",
            "<UninstallList><Filters><Filter><Name>x</Filter></Filters></UninstallList>",
            "<UninstallList><Filters><Filter><Name>&bogus;</Name></Filter></Filters></UninstallList>",
            "<Other/>",
            "<UninstallList></UninstallList><Extra/>",
            "<UninstallList><Filters><Filter><Exclude>maybe</Exclude></Filter></Filters></UninstallList>",
        ] {
            let result = std::panic::catch_unwind(|| import_bcul(payload.as_bytes(), &apps()));
            assert!(result.is_ok(), "parser panicked on {payload:?}");
            assert!(result.unwrap().is_err(), "invalid XML accepted: {payload:?}");
        }
        let invalid_utf8 = [0xff, 0xfe, 0xfd];
        assert!(import_bcul(&invalid_utf8, &apps()).is_err());
    }

    #[test]
    fn unmatched_rules_are_reported_without_failing_the_import() {
        let xml = filter_xml(&format!(
            "{}{}",
            simple_filter("present", "DisplayName", "Contains", "Contoso", false),
            simple_filter("gone", "DisplayName", "Equals", "Never Installed", false),
        ));
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(result.matched_ids, vec!["contoso-tool"]);
        assert_eq!(result.unmatched_rules, vec!["gone"]);
    }

    #[test]
    fn regex_and_unknown_targets_are_non_fatal_ignored_rules() {
        let xml = filter_xml(&format!(
            "{}{}{}",
            simple_filter("regex", "DisplayName", "Regex", "Cont.*", false),
            simple_filter("unknown", "InstallSource", "Equals", "x", false),
            simple_filter("present", "DisplayName", "Contains", "Contoso", false),
        ));
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(result.matched_ids, vec!["contoso-tool"]);
        assert_eq!(result.ignored_count(), 2);
        assert!(result
            .ignored_rules
            .iter()
            .any(|rule| rule.reason.contains("Regex")));
        assert!(result.ignored_rules.iter().any(|rule| rule
            .reason
            .contains("unsupported comparison target InstallSource")));
    }

    #[test]
    fn plain_app_name_and_key_lists_and_embedded_command_entries_are_safe() {
        let xml = "<UninstallList><Applications><Application><DisplayName>Contoso Tool</DisplayName><UninstallString>evil.exe</UninstallString></Application><Application>adobe-reader</Application><Application><Key>example-game</Key></Application></Applications><Ids><Id>adobe-reader</Id></Ids></UninstallList>";
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(
            result.matched_ids,
            vec!["adobe-reader", "contoso-tool", "example-game"]
        );
        assert!(result.unmatched_rules.is_empty());
        assert!(result.ignored_rules.iter().any(|rule| rule
            .reason
            .contains("UninstallString field ignored for safety")));
        assert!(!format!("{:?}", result).contains("evil.exe"));
    }

    #[test]
    fn entities_are_decoded_and_empty_root_is_valid() {
        let xml = filter_xml(&simple_filter(
            "amp",
            "DisplayName",
            "Contains",
            "Contoso &amp; Tool",
            false,
        ));
        // "Contoso & Tool" is not a real app; just ensure a clean unmatched result.
        let result = import_bcul(xml.as_bytes(), &apps()).unwrap();
        assert_eq!(result.unmatched_rules, vec!["amp"]);
        let result = import_bcul(b"<UninstallList/>", &apps()).unwrap();
        assert_eq!(result, BculImportResult::default());
    }
}

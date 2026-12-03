use std::io::IsTerminal;

use serde_json::json;

use crate::cli::OutputFormat;
use crate::config::Severity;
use crate::rules::{built_in_rules, Finding, ScanReport};

#[cfg(windows)]
pub fn enable_windows_vt() {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, SetConsoleOutputCP,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_OUTPUT_HANDLE,
    };

    unsafe {
        let _ = SetConsoleOutputCP(65001);
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if !handle.is_null() {
            let mut mode: u32 = 0;
            if GetConsoleMode(handle, &mut mode) != 0 {
                let _ = SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn enable_windows_vt() {}

fn use_color() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    std::io::stdout().is_terminal()
}

pub fn render_report(report: &ScanReport, format: OutputFormat, strict: bool) -> String {
    match format {
        OutputFormat::Human => render_human(report, strict, use_color()),
        OutputFormat::Agent => render_agent(report, strict),
        OutputFormat::Json => {
            serde_json::to_string_pretty(report).unwrap_or_else(|_| "{}".to_string())
        }
        OutputFormat::Sarif => render_sarif(report),
        OutputFormat::Github => render_github(report),
    }
}

pub fn render_human(report: &ScanReport, strict: bool, color: bool) -> String {
    let blocked = report.is_blocked(strict);
    let mut out = String::new();

    if color {
        if blocked {
            out.push_str(&format!(
                "\x1b[1;41;97m SLOPGATE BLOCKED \x1b[0m \x1b[1;31m{} error(s), {} warning(s)\x1b[0m · {} files · {:.2}ms · 0 LLM tokens\n",
                report.error_count, report.warn_count, report.files_scanned, report.elapsed_ms
            ));
        } else if report.warn_count > 0 {
            out.push_str(&format!(
                "\x1b[1;43;30m SLOPGATE PASSED (WITH WARNINGS) \x1b[0m \x1b[33m{} warning(s)\x1b[0m · {} files · {:.2}ms · 0 LLM tokens\n",
                report.warn_count, report.files_scanned, report.elapsed_ms
            ));
        } else {
            out.push_str(&format!(
                "\x1b[1;42;30m SLOPGATE PASSED \x1b[0m \x1b[32m0 errors · 0 warnings\x1b[0m · {} files · {:.2}ms · 0 LLM tokens\n",
                report.files_scanned, report.elapsed_ms
            ));
        }

        for f in &report.findings {
            let (badge, col) = match f.severity {
                Severity::Error => ("\x1b[1;31mERR \x1b[0m", "\x1b[31m"),
                Severity::Warn => ("\x1b[1;33mWARN\x1b[0m", "\x1b[33m"),
                Severity::Off => continue,
            };
            out.push_str(&format!(
                "  {} \x1b[1m{}:{}\x1b[0m {}[{}]\x1b[0m {}\n",
                badge, f.file, f.line, col, f.rule_id, f.message
            ));
            if !f.snippet.is_empty() {
                out.push_str(&format!("       \x1b[90m| {}\x1b[0m\n", f.snippet));
            }
        }
    } else {
        if blocked {
            out.push_str(&format!(
                "SLOPGATE BLOCKED: {} error(s), {} warning(s) · {} files · {:.2}ms · 0 LLM tokens\n",
                report.error_count, report.warn_count, report.files_scanned, report.elapsed_ms
            ));
        } else if report.warn_count > 0 {
            out.push_str(&format!(
                "SLOPGATE PASSED (WITH WARNINGS): {} warning(s) · {} files · {:.2}ms · 0 LLM tokens\n",
                report.warn_count, report.files_scanned, report.elapsed_ms
            ));
        } else {
            out.push_str(&format!(
                "SLOPGATE PASSED: 0 errors · 0 warnings · {} files · {:.2}ms · 0 LLM tokens\n",
                report.files_scanned, report.elapsed_ms
            ));
        }

        for f in &report.findings {
            let badge = match f.severity {
                Severity::Error => "ERR ",
                Severity::Warn => "WARN",
                Severity::Off => continue,
            };
            out.push_str(&format!(
                "  {} {}:{} [{}] {}\n",
                badge, f.file, f.line, f.rule_id, f.message
            ));
            if !f.snippet.is_empty() {
                out.push_str(&format!("       | {}\n", f.snippet));
            }
        }
    }

    out
}

fn render_agent(report: &ScanReport, strict: bool) -> String {
    let blocked = report.is_blocked(strict);
    let mut out = String::new();

    if blocked {
        out.push_str(&format!(
            "SLOPGATE BLOCKED ({} errors, {} warnings, {:.2}ms, 0 LLM tokens):\n",
            report.error_count, report.warn_count, report.elapsed_ms
        ));
    } else {
        out.push_str(&format!(
            "SLOPGATE PASSED (0 errors, {} warnings, {:.2}ms, 0 LLM tokens)\n",
            report.warn_count, report.elapsed_ms
        ));
    }

    for f in &report.findings {
        out.push_str(&format!(
            "- {}:{} [{}] ({}) {}\n",
            f.file,
            f.line,
            f.rule_id,
            f.severity.as_str(),
            f.message
        ));
    }
    out
}

fn render_github(report: &ScanReport) -> String {
    let mut out = String::new();
    for f in &report.findings {
        let level = match f.severity {
            Severity::Error => "error",
            Severity::Warn => "warning",
            Severity::Off => continue,
        };
        let msg = escape_github_data(&format!("[{}] {}", f.rule_id, f.message));
        if f.file == "<diff>" {
            out.push_str(&format!("::{}::{}\n", level, msg));
        } else {
            let file = escape_github_property(&f.file.replace('\\', "/"));
            out.push_str(&format!(
                "::{} file={},line={}::{}\n",
                level,
                file,
                f.line.max(1),
                msg
            ));
        }
    }
    out
}

fn escape_github_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn escape_github_property(s: &str) -> String {
    escape_github_data(s)
        .replace(':', "%3A")
        .replace(',', "%2C")
}

fn render_sarif(report: &ScanReport) -> String {
    let mut seen_rule_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rules: Vec<serde_json::Value> = built_in_rules()
        .iter()
        .map(|r| {
            seen_rule_ids.insert(r.id.to_string());
            let level = match r.default_severity {
                Severity::Error => "error",
                Severity::Warn => "warning",
                Severity::Off => "none",
            };
            json!({
                "id": r.id,
                "shortDescription": { "text": r.description },
                "defaultConfiguration": { "level": level }
            })
        })
        .collect();

    for f in &report.findings {
        if seen_rule_ids.insert(f.rule_id.clone()) {
            let level = match f.severity {
                Severity::Error => "error",
                Severity::Warn => "warning",
                Severity::Off => "none",
            };
            rules.push(json!({
                "id": f.rule_id,
                "shortDescription": { "text": f.message },
                "defaultConfiguration": { "level": level }
            }));
        }
    }

    let results: Vec<serde_json::Value> = report.findings.iter().map(finding_to_sarif).collect();
    let sarif = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "slopgate",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/F0Rextasy/slopgate",
                    "rules": rules
                }
            },
            "results": results
        }]
    });
    serde_json::to_string_pretty(&sarif).unwrap_or_else(|_| "{}".to_string())
}

fn finding_to_sarif(f: &Finding) -> serde_json::Value {
    let level = match f.severity {
        Severity::Error => "error",
        Severity::Warn => "warning",
        Severity::Off => "none",
    };
    if f.file == "<diff>" {
        // SARIF 2.1.0: omit physicalLocation for diff-wide findings instead of emitting invalid `<diff>` URI
        return json!({
            "ruleId": f.rule_id,
            "level": level,
            "message": { "text": f.message }
        });
    }
    json!({
        "ruleId": f.rule_id,
        "level": level,
        "message": { "text": f.message },
        "locations": [{
            "physicalLocation": {
                "artifactLocation": { "uri": percent_encode_uri(&f.file) },
                "region": { "startLine": f.line.max(1) }
            }
        }]
    })
}

pub fn percent_encode_uri(path: &str) -> String {
    let norm = path.replace('\\', "/");
    let mut out = String::with_capacity(norm.len());
    for b in norm.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

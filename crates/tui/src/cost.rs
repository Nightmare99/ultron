//! Cost views use actual request attribution, independent of the active model.
use std::fmt::Write;
use ultron_core::{ModelUsage, UsageKind, UsageReport};

pub fn price(usage: &ModelUsage) -> String {
    if !usage.has_estimate() {
        return if usage.tokens() > 0 {
            "unpriced"
        } else {
            "unreported"
        }
        .into();
    }
    let n = usage.estimated_usd;
    let amount = if n == 0.0 {
        "$0.00".into()
    } else if n < 0.000001 {
        "<$0.000001".into()
    } else if n < 0.01 {
        format!("${n:.6}")
    } else {
        format!("${n:.4}")
    };
    if usage.incomplete() {
        format!("{amount} partial")
    } else {
        amount
    }
}

pub fn role(kind: UsageKind) -> &'static str {
    match kind {
        UsageKind::Chat => "Chat",
        UsageKind::Subagent => "Subagent",
        UsageKind::Compaction => "Compaction",
        UsageKind::SubagentCompaction => "Subagent summary",
    }
}

pub fn report(usage: &UsageReport, width: u16) -> String {
    let total = usage.total();
    if total.requests == 0 {
        return "No requests tracked in this conversation yet.\n\nSet prices in F7 → Edit model. Rates are USD per million tokens.".into();
    }
    // Numeric fields are ASCII. Keep each value beside its unit when
    // the terminal is too narrow for two columns.
    let pair = |left: String, right: String, gap: &str| {
        let separator = if left.len() + gap.chars().count() + right.len() <= width as usize {
            gap
        } else {
            "\n"
        };
        format!("{left}{separator}{right}\n")
    };
    let mut out = pair("Estimated cost".into(), price(&total), "   ");
    let suffix = if total.requests == 1 { "" } else { "s" };
    out += &pair(
        format!("{} request{suffix}", total.requests),
        format!("{} tokens", total.tokens()),
        "   ·   ",
    );
    out.push('\n');
    out += &pair(
        format!("Input   {}", total.input),
        format!("Output   {}", total.output),
        "     ",
    );
    out += &pair(
        format!("Cache reads   {}", total.cache_read),
        format!("Writes   {}", total.cache_written),
        "    ",
    );
    if total.unpriced_tokens > 0 {
        let count = total.unpriced_tokens;
        let unit = if count == 1 {
            "token has"
        } else {
            "tokens have"
        };
        let _ = writeln!(
            out,
            "\n{count} {unit} no price. Set rates in F7 → Edit model."
        );
    }
    if total.unreported_requests > 0 {
        let _ = writeln!(
            out,
            "\nRequests without token counts   {}",
            total.unreported_requests
        );
    }
    for row in &usage.rows {
        let role = role(row.kind);
        let _ = writeln!(out, "\n{}   ·   {role}", row.model);
        let counts = pair(
            format!("{} in", row.input),
            format!("{} out", row.output),
            "   ",
        );
        out += &pair(price(row), counts.trim_end().into(), "   ·   ");
        if row.cache_read > 0 || row.cache_written > 0 {
            out += &pair(
                format!("Cache   {} read", row.cache_read),
                format!("{} written", row.cache_written),
                "   ",
            );
        }
    }
    out.push_str("\nCache counts are included in input. Prices are estimates in USD.");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_reports_keep_counts_and_units_together() {
        let report = report(
            &UsageReport {
                rows: vec![ModelUsage {
                    model: "ollama:tiny".into(),
                    requests: 1,
                    input: 1024,
                    output: 120,
                    cache_read: 300,
                    estimated_usd: 0.000677,
                    ..Default::default()
                }],
            },
            30,
        );
        assert!(report.contains("1 request   ·   1144 tokens"));
        assert!(report.contains("$0.000677\n1024 in   120 out"));
        assert!(report.contains("Cache reads   300\nWrites   0"));
    }
}

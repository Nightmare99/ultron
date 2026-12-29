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

pub fn report(usage: &UsageReport) -> String {
    let total = usage.total();
    if total.requests == 0 {
        return "No requests tracked in this conversation yet.\n\nSet prices in F7 → Edit model. Rates are USD per million tokens.".into();
    }
    let mut out = format!(
        "Estimated cost   {}\n{} requests   ·   {} tokens\n\nInput   {}     Output   {}\nCache reads   {}     Writes   {}\n",
        price(&total),
        total.requests,
        total.tokens(),
        total.input,
        total.output,
        total.cache_read,
        total.cache_written
    );
    if total.unpriced_tokens > 0 {
        let _ = write!(
            out,
            "\n{} tokens have no price. Set rates in F7 → Edit model.\n",
            total.unpriced_tokens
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
        let role = match row.kind {
            UsageKind::Chat => "Chat",
            UsageKind::Subagent => "Subagent",
            UsageKind::Compaction => "Compaction",
            UsageKind::SubagentCompaction => "Subagent summary",
        };
        let _ = write!(
            out,
            "\n{}   ·   {role}\n{}   ·   {} in   {} out\n",
            row.model,
            price(row),
            row.input,
            row.output
        );
        if row.cache_read > 0 || row.cache_written > 0 {
            let _ = writeln!(
                out,
                "Cache   {} read   {} written",
                row.cache_read, row.cache_written
            );
        }
    }
    out.push_str("\nCache counts are included in input. Prices are estimates in USD.");
    out
}

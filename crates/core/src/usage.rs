//! Account for each completed provider response at its then-current rates.
//! Detached agents can outlive the turn that saved the conversation, so a
//! small per-session ledger is updated independently of the Rig transcript.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageKind {
    #[default]
    Chat,
    Compaction,
    Subagent,
    SubagentCompaction,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    pub kind: UsageKind,
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_written: u64,
    pub unpriced_tokens: u64,
    pub unreported_requests: u64,
    pub estimated_usd: f64,
}

impl ModelUsage {
    pub fn tokens(&self) -> u64 {
        self.input.saturating_add(self.output)
    }
    pub fn has_estimate(&self) -> bool {
        self.tokens() > self.unpriced_tokens
    }
    pub fn incomplete(&self) -> bool {
        self.unpriced_tokens > 0 || self.unreported_requests > 0
    }
    fn price(&mut self, rates: &ModelOptions) {
        // OpenAI and Gemini report cache reads inside total input. The
        // Messages decoder also normalizes its split input counters this way.
        let read = self.cache_read.min(self.input);
        let written = self.cache_written.min(self.input - read);
        for (tokens, rate) in [
            (self.input - read - written, rates.cost_input),
            (self.output, rates.cost_output),
            (read, rates.cost_cache_read),
            (written, rates.cost_cache_creation),
        ] {
            if let Some(usd) = rate.filter(|r| r.is_finite() && *r >= 0.0) {
                self.estimated_usd += tokens as f64 / 1_000_000.0 * usd;
            } else {
                self.unpriced_tokens += tokens;
            }
        }
    }
    fn add(&mut self, row: &Self) {
        self.requests += row.requests;
        self.input += row.input;
        self.output += row.output;
        self.cache_read += row.cache_read;
        self.cache_written += row.cache_written;
        self.unpriced_tokens += row.unpriced_tokens;
        self.unreported_requests += row.unreported_requests;
        self.estimated_usd += row.estimated_usd;
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct UsageReport {
    pub rows: Vec<ModelUsage>,
}

impl UsageReport {
    pub fn total(&self) -> ModelUsage {
        let mut total = ModelUsage::default();
        for row in &self.rows {
            total.add(row);
        }
        total
    }
    pub fn record(&mut self, row: ModelUsage) {
        if let Some(existing) = self
            .rows
            .iter_mut()
            .find(|r| r.model == row.model && r.kind == row.kind)
        {
            existing.add(&row);
        } else {
            self.rows.push(row);
        }
    }
}

impl Backend {
    fn usage_path(&self) -> Result<PathBuf> {
        let key = self.shared.parent_session.as_ref().unwrap_or(&self.session);
        valid(key)?;
        Ok(self.store.home.join("usage").join(format!("{key}.json")))
    }
    pub fn usage(&self) -> Result<UsageReport> {
        read(&self.usage_path()?)
    }
    fn save_usage(&self, row: &ModelUsage) -> Result<()> {
        let _lock = self.store.profile_lock()?;
        let mut report = self.usage()?;
        report.record(row.clone());
        write(&self.usage_path()?, &report)
    }
}

impl Turn {
    pub(super) fn record_usage(
        &self,
        summary: bool,
        input: u64,
        output: u64,
        read: u64,
        written: u64,
    ) {
        let kind = match (self.progress.is_some(), summary) {
            (true, true) => UsageKind::SubagentCompaction,
            (true, false) => UsageKind::Subagent,
            (false, true) => UsageKind::Compaction,
            (false, false) => UsageKind::Chat,
        };
        let mut row = ModelUsage {
            model: self.app.target().to_owned(),
            kind,
            requests: 1,
            input,
            output,
            cache_read: read,
            cache_written: written,
            unreported_requests: u64::from(input == 0 && output == 0),
            ..Default::default()
        };
        row.price(&self.app.options());
        if self.app.save_usage(&row).is_err() {
            self.log("ERROR", "usage.save_failed");
            self.emit(Event::Notice(
                "Could not save this model's usage. This session's cost history may be incomplete."
                    .into(),
            ));
        }
        if row.has_estimate() {
            self.log(
                "INFO",
                &format!(
                    "usage.estimate kind={kind:?} usd={:.8} unpriced_tokens={}",
                    row.estimated_usd, row.unpriced_tokens
                ),
            );
        }
        self.emit(Event::ModelUsage(row));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_provider::*;

    #[test]
    fn cache_slices_are_charged_once_and_missing_rates_are_distinct_from_free() {
        let mut row = ModelUsage {
            input: 1_000_000,
            output: 100_000,
            cache_read: 700_000,
            cache_written: 100_000,
            ..Default::default()
        };
        row.price(&ModelOptions {
            cost_input: Some(2.),
            cost_output: Some(10.),
            cost_cache_read: Some(0.25),
            cost_cache_creation: Some(3.),
            ..Default::default()
        });
        assert!((row.estimated_usd - 1.875).abs() < 1e-10);
        assert!(row.has_estimate() && !row.incomplete());
        let mut row = ModelUsage {
            input: 200,
            output: 100,
            ..Default::default()
        };
        row.price(&ModelOptions {
            cost_input: Some(0.),
            ..Default::default()
        });
        assert!(row.has_estimate() && row.incomplete());
        assert_eq!(row.unpriced_tokens, 100);
    }

    #[tokio::test]
    async fn estimates_survive_rate_changes_resume_and_fork_without_rebilling() {
        let (_dir, mut b, listener) = setup().await;
        let (tx, _rx) = channel();
        for price in [2., 4.] {
            b.settings.options.get_mut(&b.model).unwrap().cost_input = Some(price);
            let (result, _) = tokio::join!(
                b.turn("test".into(), None, tx.clone()),
                respond_with_usage(
                    &listener,
                    json!({"content":"ok"}),
                    200,
                    json!({"prompt_tokens":1000})
                )
            );
            result.unwrap();
        }
        let saved = b.session.clone();
        let fork = b.store.fork(&saved, None).unwrap();
        b.reset(Some(fork.id)).unwrap();
        assert!(b.usage().unwrap().rows.is_empty());
        b.reset(Some(saved)).unwrap();
        let total = b.usage().unwrap().total();
        assert_eq!(total.requests, 2);
        assert!((total.estimated_usd - 0.006).abs() < 1e-10);
    }
}

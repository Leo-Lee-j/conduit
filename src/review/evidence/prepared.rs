use super::*;
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreparedCheck {
    pub checked_at: u64,
    pub observed: Checked,
}

impl Checked {
    /// Bounded Git reads only. Patch identity and full-worktree identity are
    /// separate observations, not an atomic filesystem snapshot.
    pub fn read(binding: &Binding, cancel: &AtomicBool) -> Self {
        let unavailable = || conduit::i18n::text("review.evidence_unavailable");
        let patch = binding.query.as_ref().map_or_else(
            || Err(unavailable()),
            |query| query.read(&binding.target, cancel),
        );
        let worktree = binding
            .controlled
            .as_ref()
            .filter(|runs| !runs.records.is_empty())
            .map(|_| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(unavailable());
                }
                let _permit = crate::review::execution::observation::Permit::acquire()
                    .ok_or_else(|| conduit::i18n::text("review.snapshot_busy"))?;
                git::observation::read(&binding.target.workspace, &binding.target.workspace)
                    .map_err(|error| error.label().to_owned())
            });
        Self { patch, worktree }
    }
}

impl Evidence {
    /// Consumes an unsealed preparation. Saved reports and their briefs are
    /// never rewritten by later UI freshness checks.
    pub fn with_prepared_check(
        mut self,
        check: PreparedCheck,
        tasks: &[WorkItem],
    ) -> Result<(Self, String), String> {
        if self.binding.prepared.is_some() {
            return Err(conduit::i18n::text("review.draft_outdated"));
        }
        self.binding.prepared = Some(check);
        let evidence = Self::seal(self.binding)?;
        let tasks = linked(
            &evidence.binding.target.workspace,
            evidence.binding.source.as_ref(),
            tasks,
        );
        let context = evidence.context(&tasks)?;
        Ok((evidence, context))
    }

    pub fn prepared_summary(&self) -> Option<String> {
        let prepared = self.binding.prepared.as_ref()?;
        let patch = match &prepared.observed.patch {
            Ok(patch) if patch == &self.binding.patch => "review.prepared_patch_matches",
            Ok(_) => "review.evidence_code_changed",
            Err(_) => "review.evidence_code_unknown",
        };
        let mut summary = conduit::i18n::format(
            "review.prepared_at",
            &[
                (
                    "time",
                    chrono::DateTime::from_timestamp(prepared.checked_at as i64, 0)
                        .map(|time| time.format("%Y-%m-%d %H:%M:%S UTC").to_string())
                        .unwrap_or_default(),
                ),
                ("patch", conduit::i18n::text(patch)),
            ],
        );
        if let Some(runs) = &self.binding.controlled {
            let current = prepared
                .observed
                .worktree
                .as_ref()
                .and_then(|r| r.as_ref().ok());
            for run in &runs.records {
                summary.push_str(&format!(
                    "\n{} · {} · {} · {}",
                    run.record.name,
                    run.record
                        .result
                        .as_ref()
                        .map(|r| r.outcome.label())
                        .unwrap_or_else(|| conduit::i18n::text("review.controlled_pending")),
                    run.applicability(current).label(),
                    run.requirements_status(&self.binding).label(),
                ));
            }
        }
        Some(summary)
    }
}

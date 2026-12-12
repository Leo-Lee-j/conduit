//! Cross-engine reviews and repair handoffs only prepare drafts; users send them.
use super::*;
use crate::review::follow_up::Repair;

impl ConduitApp {
    pub(super) fn prepare_cross_review(
        &mut self,
        workspace: &Path,
        key: &str,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let review = self
            .store
            .reviews
            .ai
            .iter()
            .find(|r| r.key == key && r.target.workspace == workspace)
            .ok_or_else(|| label("review.target_missing").to_owned())?
            .cross_check(provider)?;
        self.save_structured_review(review, provider, window, cx)
    }

    pub(super) fn prepare_repair(
        &mut self,
        workspace: &Path,
        id: u64,
        session: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if session.is_some_and(|id| {
            self.store
                .workspaces
                .iter()
                .find(|w| w.path == workspace)
                .and_then(|w| w.sessions.iter().find(|s| s.id == id && !s.archived))
                .is_none_or(|s| s.permission == PermissionLevel::ReadOnly)
        }) {
            return Err(label("review.cannot_attach").into());
        }
        let note = self
            .store
            .reviews
            .comments
            .iter()
            .find(|c| {
                c.id == id
                    && c.target.workspace == workspace
                    && !matches!(c.status, Status::Resolved | Status::Dismissed)
            })
            .ok_or_else(|| label("review.target_missing").to_owned())?;
        let revision = note
            .repair
            .as_ref()
            .map_or(0, |r| r.revision)
            .checked_add(1)
            .ok_or_else(|| label("review.verify_storage").to_owned())?;
        let feedback = self.store.reviews.feedback(&note.target, &[id], "")?;
        let prompt = conduit::i18n::format("review.repair_prompt", &[("feedback", feedback)]);
        if prompt.len() > review::MAX_FEEDBACK_BYTES {
            return Err(label("review.feedback_limit").into());
        }
        self.append_review_draft(workspace, session, None, &prompt, window, cx)?;
        let session = self
            .session(self.selected_session.expect("repair draft session"))
            .expect("repair session exists");
        let repair = Repair {
            revision,
            session: session.id,
            session_created_at: session.created_at,
            prepared_at: review::evidence::now(),
            reported_at: None,
        };
        self.store
            .reviews
            .comments
            .iter_mut()
            .find(|c| c.id == id)
            .unwrap()
            .repair = Some(repair);
        self.persist();
        cx.notify();
        Ok(())
    }

    pub(super) fn report_repair(
        &mut self,
        workspace: &Path,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.writable || self.closing {
            return Err(label("review.cannot_attach").into());
        }
        let note = self
            .store
            .reviews
            .comments
            .iter_mut()
            .find(|c| {
                c.id == id
                    && c.target.workspace == workspace
                    && !matches!(c.status, Status::Resolved | Status::Dismissed)
            })
            .ok_or_else(|| label("review.target_missing").to_owned())?;
        let repair = note
            .repair
            .as_mut()
            .ok_or_else(|| label("review.repair_first").to_owned())?;
        repair.revision = repair
            .revision
            .checked_add(1)
            .ok_or_else(|| label("review.verify_storage").to_owned())?;
        repair.reported_at = Some(review::evidence::now());
        self.persist();
        cx.notify();
        Ok(())
    }
}

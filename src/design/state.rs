use super::*;
use std::collections::HashSet;

impl DesignState {
    pub fn project(&self, id: u64) -> Option<&DesignProject> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn conversation_owner(&self, session: u64) -> Option<&DesignProject> {
        self.projects.iter().find(|p| p.owns_conversation(session))
    }

    /// Attach a fresh conversation or restore one of this project's previous ones.
    pub fn activate_conversation(&mut self, project_id: u64, session: u64) -> DesignResult<()> {
        valid_session(Some(session))?;
        self.project(project_id)
            .ok_or("Design project not found.")?
            .ensure_supported()?;
        if self.projects.iter().any(|p| {
            (p.id != project_id && p.owns_conversation(session))
                || p.binding_for_session(session).is_some()
        }) {
            return Err("Conversation is already bound to another role or project.".into());
        }
        let project = self
            .project_mut(project_id)
            .ok_or("Design project not found.")?;
        if project.design_session != Some(session) {
            project.design_session_history.retain(|id| *id != session);
            if let Some(previous) = project.design_session.replace(session) {
                project.design_session_history.push(previous);
            }
        }
        Ok(())
    }

    /// Intended for editable project metadata. Prefer guarded state operations for
    /// history and bindings; validate() is available at the persistence boundary.
    pub fn project_mut(&mut self, id: u64) -> Option<&mut DesignProject> {
        self.projects.iter_mut().find(|project| project.id == id)
    }

    #[cfg(test)]
    pub fn create_project(
        &mut self,
        task: &crate::workflow::WorkItem,
        design_session: Option<u64>,
    ) -> DesignResult<u64> {
        self.create_project_with_type(task, design_session, ProjectType::default())
    }

    pub(crate) fn create_project_with_type(
        &mut self,
        task: &crate::workflow::WorkItem,
        design_session: Option<u64>,
        project_type: ProjectType,
    ) -> DesignResult<u64> {
        project_type.handler()?;
        capture::validate_task(task)?;
        self.upsert_project(DesignProject {
            task_id: task.id,
            workspace: task.workspace.clone(),
            title: task.title.clone(),
            design_session,
            project_type,
            ..Default::default()
        })
    }

    /// id=0 creates a project. Updates can edit metadata, but cannot alter task
    /// identity/history/view/binding. Use the explicit operations below for those.
    pub fn upsert_project(&mut self, mut project: DesignProject) -> DesignResult<u64> {
        project.title = project.title.trim().to_owned();
        validate_project(&project, project.id == 0)?;
        if project.id == 0 {
            project.ensure_supported()?;
            if project.design_session.is_some_and(|id| {
                self.projects
                    .iter()
                    .any(|p| p.owns_conversation(id) || p.binding_for_session(id).is_some())
            }) {
                return Err("Conversation is already bound to another role or project.".into());
            }
            if self.projects.len() >= 500
                || !project.design_session_history.is_empty()
                || !project.revisions.is_empty()
                || project.viewed_revision.is_some()
                || project.implementation.is_some()
                || !project.implementation_history.is_empty()
            {
                return Err(
                    "New design projects must have empty history (limit: 500 projects).".into(),
                );
            }
            let id = self
                .projects
                .iter()
                .map(|p| p.id)
                .max()
                .unwrap_or(0)
                .max(self.next_id)
                .checked_add(1)
                .filter(|id| *id != u64::MAX)
                .ok_or("Design project ID space exhausted.")?;
            project.id = id;
            self.projects.push(project);
            self.next_id = id;
            self.selected_project = Some(id);
            Ok(id)
        } else {
            let previous = self
                .project_mut(project.id)
                .ok_or("Design project not found.")?;
            if previous.task_id != project.task_id || previous.workspace != project.workspace {
                return Err("A design project's task and workspace cannot be reassigned.".into());
            }
            if previous.project_type != project.project_type {
                return Err("A design project's type cannot be reassigned.".into());
            }
            if previous.design_session != project.design_session
                || previous.design_session_history != project.design_session_history
                || previous.revisions != project.revisions
                || previous.viewed_revision != project.viewed_revision
                || previous.implementation != project.implementation
                || previous.implementation_history != project.implementation_history
            {
                return Err("Use add_revision, select_revision or bind_implementation explicitly; history cannot be rewritten.".into());
            }
            let id = project.id;
            *previous = project;
            Ok(id)
        }
    }

    pub fn select_project(&mut self, id: u64) -> DesignResult<()> {
        self.project(id)
            .ok_or("Design project not found.")?
            .ensure_supported()?;
        self.selected_project = Some(id);
        Ok(())
    }

    pub fn add_revision(&mut self, project_id: u64, revision: DesignRevision) -> DesignResult<()> {
        capture::validate_revision(&revision)?;
        if revision.publication.as_ref() != Some(&capture::publication_seal(&revision)?) {
            return Err("Only an unchanged, successfully captured or verified revision can be added. Use load_revision to restore it.".into());
        }
        let project = self
            .project_mut(project_id)
            .ok_or("Design project not found.")?;
        if project.task_id != revision.task_id || project.workspace != revision.workspace {
            return Err("Revision task/workspace does not match the design project.".into());
        }
        project.ensure_supported()?;
        if revision.project_type()? != &project.project_type {
            return Err("Design revision type does not match the project.".into());
        }
        if project.revisions.iter().any(|r| r.id == revision.id) {
            return Err("A revision ID cannot be reused or overwritten.".into());
        }
        project.viewed_revision = Some(revision.id.clone());
        project.revisions.push(revision);
        // Deliberately leave implementation untouched, even when viewing a new revision.
        Ok(())
    }

    pub fn select_revision(&mut self, project_id: u64, revision_id: &str) -> DesignResult<()> {
        let project = self
            .project_mut(project_id)
            .ok_or("Design project not found.")?;
        project.ensure_supported()?;
        project
            .revision(revision_id)
            .ok_or("Design revision not found.")?;
        project.viewed_revision = Some(revision_id.into());
        Ok(())
    }

    pub fn bind_implementation(
        &mut self,
        project_id: u64,
        coding_session: u64,
        revision_id: &str,
    ) -> DesignResult<()> {
        valid_session(Some(coding_session))?;
        if self.projects.iter().any(|project| {
            project.id != project_id
                && (project.owns_conversation(coding_session)
                    || project.binding_for_session(coding_session).is_some())
        }) {
            return Err("This coding session already belongs to another design project. Create a new coding session for this handoff.".into());
        }
        let project = self
            .project_mut(project_id)
            .ok_or("Design project not found.")?;
        if project.owns_conversation(coding_session) {
            return Err("Design and implementation must use separate sessions.".into());
        }
        project.ensure_supported()?;
        project
            .revision(revision_id)
            .ok_or("Design revision not found.")?;
        if let Some(existing) = project.binding_for_session(coding_session) {
            if existing.revision_id == revision_id {
                // Re-opening an older session must not displace the current one.
                return Ok(());
            }
            return Err("This coding session already has a design baseline. Create a new coding session to adopt another revision.".into());
        }
        if let Some(previous) = project.implementation.take() {
            project.implementation_history.push(previous);
        }
        project.implementation = Some(ImplementationBinding {
            coding_session,
            revision_id: revision_id.into(),
        });
        Ok(())
    }

    /// Pure validation for data loaded from serde; no traversal or process startup.
    pub fn validate(&self) -> DesignResult<()> {
        if self.projects.len() > 500 {
            return Err("Too many design projects.".into());
        }
        let mut ids = HashSet::new();
        let mut owned_sessions = HashSet::new();
        for project in &self.projects {
            validate_project(project, false)?;
            if !ids.insert(project.id) {
                return Err("Duplicate design project IDs.".into());
            }
            for session in project.conversations() {
                valid_session(Some(session))?;
                if !owned_sessions.insert(session) {
                    return Err("A design conversation must have a single owner.".into());
                }
            }
            for binding in project
                .implementation
                .iter()
                .chain(project.implementation_history.iter())
            {
                if !owned_sessions.insert(binding.coding_session) {
                    return Err(
                        "A coding session cannot have baselines in multiple design projects."
                            .into(),
                    );
                }
            }
        }
        // selected_project is a navigation bookmark. A stale bookmark must not
        // prevent loading unrelated workspaces, drafts or valid project history.
        Ok(())
    }
}

impl DesignProject {
    /// Unsupported projects remain serializable and visible in the picker, but
    /// cannot execute, preview, migrate, capture or adopt a differently typed baseline.
    pub(crate) fn ensure_supported(&self) -> DesignResult<()> {
        self.project_type.handler()?;
        for revision in &self.revisions {
            let project_type = revision.project_type()?;
            project_type.handler()?;
            if project_type != &self.project_type {
                return Err("Design revision type does not match the project.".into());
            }
        }
        Ok(())
    }

    pub fn conversations(&self) -> impl Iterator<Item = u64> + '_ {
        self.design_session
            .into_iter()
            .chain(self.design_session_history.iter().rev().copied())
    }

    pub fn owns_conversation(&self, id: u64) -> bool {
        self.design_session == Some(id) || self.design_session_history.contains(&id)
    }

    pub fn binding_for_session(&self, coding_session: u64) -> Option<&ImplementationBinding> {
        self.implementation
            .iter()
            .chain(self.implementation_history.iter())
            .find(|binding| binding.coding_session == coding_session)
    }

    pub fn revision(&self, id: &str) -> Option<&DesignRevision> {
        self.revisions.iter().find(|revision| revision.id == id)
    }

    pub fn viewed(&self) -> Option<&DesignRevision> {
        self.viewed_revision
            .as_deref()
            .and_then(|id| self.revision(id))
    }

    pub fn adopted(&self) -> Option<&DesignRevision> {
        self.implementation
            .as_ref()
            .and_then(|binding| self.revision(&binding.revision_id))
    }
}

fn valid_session(session: Option<u64>) -> DesignResult<()> {
    if session.is_some_and(|id| id == 0 || id == u64::MAX) {
        return Err("Invalid design/coding session ID.".into());
    }
    Ok(())
}

fn validate_project(project: &DesignProject, creating: bool) -> DesignResult<()> {
    if let Some(storage) = &project.storage {
        storage.validate()?;
    }
    if (!creating && project.id == 0)
        || project.id == u64::MAX
        || project.task_id == 0
        || project.task_id == u64::MAX
        || !project.workspace.is_absolute()
        || project.title.trim().is_empty()
        || project.title.len() > 256
    {
        return Err("Invalid design project identity/title/workspace.".into());
    }
    valid_session(project.design_session)?;
    if project
        .source_root
        .as_ref()
        .is_some_and(|root| !root.is_absolute())
    {
        return Err("Design source directory must be absolute.".into());
    }
    if let Some(entry) = &project.entry {
        paths::relative(entry)?;
        if project.source_root.is_none() {
            return Err("Select an artwork directory before its entry.".into());
        }
    }
    project.validate_artboards()?;
    let mut ids = HashSet::new();
    for revision in &project.revisions {
        capture::validate_revision(revision)?;
        let revision_type = revision.project_type()?;
        if project.project_type.handler().is_ok()
            && revision_type.handler().is_ok()
            && revision_type != &project.project_type
        {
            return Err("Design revision type does not match the project.".into());
        }
        if revision.task_id != project.task_id
            || revision.workspace != project.workspace
            || !ids.insert(&revision.id)
        {
            return Err("Invalid design revision history.".into());
        }
    }
    if project
        .viewed_revision
        .as_ref()
        .is_some_and(|id| !ids.contains(id))
    {
        return Err("Viewed design revision is missing.".into());
    }
    let mut sessions = HashSet::new();
    for binding in project
        .implementation
        .iter()
        .chain(project.implementation_history.iter())
    {
        valid_session(Some(binding.coding_session))?;
        if !ids.contains(&binding.revision_id)
            || project.owns_conversation(binding.coding_session)
            || !sessions.insert(binding.coding_session)
        {
            return Err("Invalid implementation binding.".into());
        }
    }
    Ok(())
}

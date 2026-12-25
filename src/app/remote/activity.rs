use super::*;

impl ConduitApp {
    pub(super) fn remote_external_state(&self, session: &SessionRecord) -> Option<&'static str> {
        if session.provider != Provider::Codex {
            return None;
        }
        let id = session.native_id.as_ref().filter(|id| !id.is_empty())?;
        Some(
            self.remote
                .activity
                .get(id)
                .map_or("external_unknown", |value| value.state(remote::now())),
        )
    }

    pub(super) fn remote_external_blocked(&self, id: u64) -> bool {
        self.session(id)
            .and_then(|session| self.remote_external_state(session))
            .is_some_and(|state| state != "idle")
    }

    pub(super) fn watch_remote_activity(
        &mut self,
        host: &Host,
        query: &Read,
        cx: &mut Context<Self>,
    ) {
        let target = match query {
            Read::Session(id)
            | Read::Models(id)
            | Read::Permission(id)
            | Read::Metadata(id)
            | Read::Approvals(id)
            | Read::Messages { session: id, .. } => Some(*id),
            _ => None,
        };
        let now = Instant::now();
        let mut sessions: Vec<_> = self
            .store
            .workspaces
            .iter()
            .filter(|space| match query {
                Read::Sessions { workspace, .. } => workspace_id(host, &space.path) == *workspace,
                _ => target.is_some(),
            })
            .flat_map(Workspace::visible_sessions)
            .filter(|session| match query {
                Read::Sessions { archived, .. } => session.archived == *archived,
                _ => target == Some(session.id),
            })
            .collect();
        sessions.sort_unstable_by_key(|session| {
            std::cmp::Reverse((session.pinned, session.last_activity_at(), session.id))
        });
        let offset = if let Read::Sessions { offset, .. } = query {
            *offset
        } else {
            0
        };
        for session in sessions.into_iter().skip(offset).take(remote::PAGE_SIZE) {
            if session.provider == Provider::Codex
                && let Some(id) = session.native_id.as_ref().filter(|id| !id.is_empty())
            {
                self.remote.activity_interests.insert(id.clone(), now);
            }
        }
        self.poll_remote_activity(cx);
    }

    pub(super) fn poll_remote_activity(&mut self, cx: &mut Context<Self>) {
        if self.remote.activity_pending
            || self
                .remote
                .activity_checked
                .is_some_and(|time| time.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.remote
            .activity_interests
            .retain(|_, time| time.elapsed() < Duration::from_secs(30));
        let mut ids: Vec<_> = self.remote.activity_interests.keys().cloned().collect();
        if ids.is_empty() {
            return;
        }
        // New/old observations go first, so a large directory cannot starve later sessions.
        ids.sort_by_key(|id| {
            self.remote
                .activity
                .get(id)
                .map_or(0, |value| value.checked_at)
        });
        ids.truncate(64);
        let mut reader = self.remote.activity_reader.take().unwrap_or_default();
        self.remote.activity_pending = true;
        self.remote.activity_checked = Some(Instant::now());
        let worker = cx.background_executor().spawn(async move {
            let results = reader.scan(&ids, remote::now());
            (reader, results)
        });
        cx.spawn(async move |this, cx| {
            let (reader, results) = worker.await;
            let _ = this.update(cx, |app, cx| {
                app.remote.activity_reader = Some(reader);
                app.remote.activity_pending = false;
                app.remote.activity.extend(results);
                if let Some(server) = &app.remote.server {
                    server.host.changed();
                }
                cx.notify();
            });
        })
        .detach();
    }
}

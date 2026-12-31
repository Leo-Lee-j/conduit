use super::*;
use crate::remote::client::events::Event;

pub(super) struct Realtime {
    task: Task<()>,
    generation: u64,
    active: bool,
    pub(super) connected: bool,
    pub(super) epoch: Option<String>,
    revision: Option<String>,
    retry_at: Instant,
    retry_seconds: u64,
    started: Instant,
    last_poll: Instant,
    pub(super) last_fetch: Instant,
    pub(super) refresh_requested: bool,
    pub(super) tail: LiveTail,
}

impl Default for Realtime {
    fn default() -> Self {
        Self {
            task: Task::ready(()),
            generation: 0,
            active: false,
            connected: false,
            epoch: None,
            revision: None,
            retry_at: Instant::now(),
            retry_seconds: 1,
            started: Instant::now(),
            last_poll: Instant::now(),
            last_fetch: Instant::now(),
            refresh_requested: false,
            tail: LiveTail::default(),
        }
    }
}

impl Realtime {
    pub(super) fn stop(&mut self) {
        self.task = Task::ready(());
        self.generation = self.generation.wrapping_add(1);
        self.active = false;
        self.connected = false;
        self.epoch = None;
        self.revision = None;
        self.refresh_requested = false;
        self.tail.updates.clear();
    }
}

#[derive(Default)]
pub(super) struct LiveTail {
    pub(super) sequence: u64,
    updates: Vec<Update>,
}

struct Update {
    sequence: u64,
    epoch: String,
    run: String,
    item: Value,
}

impl LiveTail {
    fn push(&mut self, epoch: String, run: String, item: Value) {
        self.sequence = self.sequence.wrapping_add(1);
        self.updates
            .retain(|update| update.item["id"] != item["id"]);
        self.updates.push(Update {
            sequence: self.sequence,
            epoch,
            run,
            item,
        });
        if self.updates.len() > 64 {
            self.updates.remove(0);
        }
    }

    pub(super) fn reconcile(
        &mut self,
        history: &mut History,
        epoch: &str,
        run: Option<&str>,
        started: u64,
        tail_page: bool,
    ) {
        if tail_page {
            // A snapshot begun before this event cannot replace its newer text.
            // A later snapshot is authoritative, including corrections/removals.
            self.updates
                .retain(|update| update.sequence > started && update.epoch == epoch);
        }
        for update in &self.updates {
            if update.epoch == epoch && Some(update.run.as_str()) == run {
                history.upsert_live(update.item.clone());
            }
        }
    }
}

impl History {
    fn upsert_live(&mut self, item: Value) {
        if let Some(current) = self
            .items
            .iter_mut()
            .find(|current| current["id"] == item["id"])
        {
            if current["kind"] != "assistant" || *current == item {
                return;
            }
            // Live events carry only a bounded prefix. Never shrink a full
            // reply that a concurrent page fetch has already supplied.
            if item["content_truncated"] == true
                && let Some(full) = current["item"]["text"].as_str()
                && let Some(prefix) = item["text_preview"].as_str()
                && full.starts_with(prefix)
            {
                return;
            }
            *current = item;
        } else {
            self.items.push(item);
            if self.items.len() > MAX_HISTORY_ITEMS {
                self.items.remove(0);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }
}

impl RemoteReader {
    pub(in crate::app::remote::desktop) fn suspend(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.realtime.stop();
        self.generation = self.generation.wrapping_add(1);
        self._request = Task::ready(());
        self._diff_request = Task::ready(());
        self.busy = false;
        self.history.reset();
        self.approval = None;
        self.form = None;
        self.fresh = None;
        cx.notify();
    }

    pub(super) fn tick_realtime(&mut self, cx: &mut Context<Self>) {
        let poll = self.realtime.last_poll.elapsed() >= Duration::from_secs(3);
        if poll {
            self.realtime.last_poll = Instant::now();
            self.check_command(false, cx);
        }
        if !self.open {
            return;
        }
        // Also covers programmatic dialog replacement, whose close callback may
        // not run. Closed readers retain drafts/receipts, never a live stream.
        if self.last_render.elapsed() >= Duration::from_secs(10) {
            if self.realtime.active || self.busy || self.fresh.is_some() {
                self.suspend(cx);
                // A minimized window can render this still-open dialog again.
                self.open = true;
            }
            return;
        }
        self.ensure_events(cx);
        if poll
            || (self.realtime.refresh_requested
                && self.realtime.last_fetch.elapsed() >= Duration::from_millis(500))
        {
            self.fetch(None, cx);
        }
    }

    pub(super) fn ensure_events(&mut self, cx: &mut Context<Self>) {
        if !self.open
            || self.detached
            || self.realtime.active
            || Instant::now() < self.realtime.retry_at
        {
            return;
        }
        self.realtime.active = true;
        self.realtime.started = Instant::now();
        let generation = self.realtime.generation;
        let saved = self.saved.clone();
        let id = self.id.clone();
        self.realtime.task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = saved.client().map_err(|e| e.to_string())?;
                    client.events(saved.token()?, id).map_err(|e| e.to_string())
                })
                .await;
            let stream = match result {
                Ok(stream) => stream,
                Err(_) => {
                    let _ = this.update(cx, |reader, cx| reader.events_failed(generation, cx));
                    return;
                }
            };
            loop {
                let event = stream.recv().await;
                let failed = event.is_err();
                let keep = this
                    .update(cx, |reader, cx| {
                        if reader.realtime.generation != generation
                            || !reader.open
                            || reader.detached
                        {
                            return false;
                        }
                        match event {
                            Ok(event) => reader.accept_event(event, cx),
                            Err(_) => reader.events_failed(generation, cx),
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep || failed {
                    break;
                }
            }
        });
    }

    fn events_failed(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.realtime.generation != generation {
            return;
        }
        self.realtime.active = false;
        self.realtime.connected = false;
        self.realtime.revision = None;
        self.realtime.retry_at = Instant::now() + Duration::from_secs(self.realtime.retry_seconds);
        self.realtime.retry_seconds = (self.realtime.retry_seconds * 2).min(30);
        self.realtime.refresh_requested = true;
        self.fresh = None;
        self.generation = self.generation.wrapping_add(1);
        cx.notify();
    }

    pub(super) fn accept_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Refresh { epoch, revision } => {
                if self.epoch.as_deref() != Some(epoch.as_str()) {
                    self.history.reset();
                    self.session = None;
                    self.system = Value::Null;
                    self.approval = None;
                    self.form = None;
                    self.realtime.tail.updates.clear();
                    self.epoch = Some(epoch.clone());
                    self.generation = self.generation.wrapping_add(1);
                }
                if self.realtime.epoch.as_ref() != Some(&epoch)
                    || self.realtime.revision.as_ref() != Some(&revision)
                {
                    self.realtime.refresh_requested = true;
                    self.fresh = None;
                }
                self.realtime.epoch = Some(epoch);
                self.realtime.revision = Some(revision);
                self.realtime.connected = true;
                if self.realtime.started.elapsed() >= Duration::from_secs(30) {
                    self.realtime.retry_seconds = 1;
                }
            }
            Event::Live { epoch, run, item } => {
                if self.epoch.as_deref() != Some(epoch.as_str()) || item["session_id"] != self.id {
                    return;
                }
                if self.session.as_ref().and_then(|s| s["run_id"].as_str()) == Some(run.as_str()) {
                    self.history.upsert_live(item.clone());
                } else {
                    self.realtime.refresh_requested = true;
                    self.fresh = None;
                }
                self.realtime.tail.push(epoch, run, item);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests;

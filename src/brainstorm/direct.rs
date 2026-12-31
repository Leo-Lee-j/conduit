//! Text-only discussions. The parent owns a slot while its planned helpers run.
use super::*;
use std::{collections::BTreeSet, path::Path, sync::Arc};

pub const MAX_MATERIAL_BYTES: usize = 12_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub provider: String,
    pub model: String,
    pub destination: String,
    /// Digest of the complete request URL, including query parameters.
    /// The query itself can contain credentials and must not be persisted here.
    #[serde(default)]
    pub fingerprint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    pub id: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub task: TaskRef,
    pub session: SessionId,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Plan {
    pub routes: [Route; 2],
    pub material: String,
    pub helpers: [u8; 2],
    pub task: Option<TaskRef>,
    pub handoff: Option<Handoff>,
    dispatched: BTreeSet<RunId>,
    #[serde(default)]
    released: BTreeSet<RunId>,
    results: BTreeMap<RunId, Reply>,
    next_seat: Seat,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Reply {
    Text(Arc<str>),
    Failed(String),
    Unknown(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Proposal(Seat),
    Helper(Seat, usize),
    Host,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub role: Role,
    pub route: Route,
    pub goal: String,
    pub material: String,
    pub inputs: Vec<(Seat, Arc<str>)>,
}

#[derive(Clone, Debug)]
pub struct Dispatch {
    pub id: RunId,
    pub job: Option<Job>,
}

impl Plan {
    pub(super) fn has_dispatch_intent(&self, id: RunId) -> bool {
        self.dispatched.contains(&id)
    }

    pub fn new(
        routes: [Route; 2],
        material: String,
        helpers: [u8; 2],
        task: Option<TaskRef>,
    ) -> Self {
        Self {
            routes,
            material,
            helpers: helpers.map(|count| count.min(3)),
            task,
            handoff: None,
            dispatched: BTreeSet::new(),
            released: BTreeSet::new(),
            results: BTreeMap::new(),
            next_seat: Seat::First,
        }
    }
}

impl Discussion {
    pub fn with_direct_plan(mut self, plan: Plan) -> Result<Self, AdmissionError> {
        if self.goal.len() + plan.material.len() > MAX_MATERIAL_BYTES {
            return Err(AdmissionError::InvalidDiscussion);
        }
        self.direct = Some(plan);
        Ok(self)
    }

    pub fn direct_plan(&self) -> Option<&Plan> {
        self.direct.as_ref()
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn goal(&self) -> &str {
        &self.goal
    }

    pub fn child_limits(&self) -> (u8, [Option<u8>; 2]) {
        (self.child_limit, self.session_limits)
    }

    pub fn record_handoff(&mut self, handoff: Handoff) {
        if let Some(plan) = &mut self.direct {
            plan.handoff = Some(handoff);
        }
    }

    pub fn direct_rows(&self) -> impl Iterator<Item = (RunId, Role, RunState, Option<&Reply>)> {
        self.runs.iter().filter_map(|(&id, run)| {
            let plan = self.direct.as_ref()?;
            Some((
                id,
                self.role(id, run.kind)?,
                run.state,
                plan.results.get(&id),
            ))
        })
    }

    pub fn direct_host_output(&self) -> Option<&str> {
        let (id, run) = self.latest(Kind::Host)?;
        run.output.as_ref()?;
        self.text(id).map(AsRef::as_ref)
    }

    pub fn retry_direct(&mut self, role: Role) -> bool {
        if self.direct.is_none() || self.paused {
            return false;
        }
        let kind = match role {
            Role::Proposal(seat) => Kind::Proposal(seat),
            Role::Host => Kind::Host,
            Role::Helper(..) => return false,
        };
        if !self
            .latest(kind)
            .is_some_and(|(_, run)| !run.active() && run.output.is_none())
        {
            return false;
        }
        match role {
            Role::Proposal(seat) => self.reserve_proposal(seat, ChildControl::Managed),
            Role::Host => self.reserve_host(),
            Role::Helper(..) => unreachable!(),
        }
        .is_ok()
    }

    pub fn direct_needs_retry(&self, id: RunId, role: Role) -> bool {
        let kind = match role {
            Role::Proposal(seat) if !self.skipped[seat.index()] => Kind::Proposal(seat),
            Role::Host => Kind::Host,
            _ => return false,
        };
        self.latest(kind)
            .is_some_and(|(latest, run)| latest == id && !run.active() && run.output.is_none())
    }

    /// Produce a single intent to persist before any model request is allowed.
    pub fn next_direct(&mut self) -> Option<Dispatch> {
        self.direct.as_ref()?;
        if self.paused || self.phase() == Phase::Complete {
            return None;
        }
        if self.phase() == Phase::HostReady && self.latest(Kind::Host).is_none() {
            self.reserve_host().ok()?;
        }
        if self.phase() == Phase::Proposals {
            for seat in Seat::ALL {
                if self.latest(Kind::Proposal(seat)).is_none() && !self.skipped[seat.index()] {
                    self.reserve_proposal(seat, ChildControl::Managed).ok();
                }
            }
        }
        let plan = self.direct.as_ref().unwrap();
        for (&id, run) in &self.runs {
            if run.revision != self.revision
                || run.state != RunState::Reserved
                || plan.dispatched.contains(&id)
            {
                continue;
            }
            if let Kind::Proposal(seat) = run.kind {
                if !self.skipped[seat.index()] {
                    self.direct.as_mut().unwrap().dispatched.insert(id);
                    return Some(Dispatch { id, job: None });
                }
            } else {
                return self.dispatch_model(id);
            }
        }
        let next = plan.next_seat;
        let other = match next {
            Seat::First => Seat::Second,
            Seat::Second => Seat::First,
        };
        for seat in [next, other] {
            let Some((parent, run)) = self.latest(Kind::Proposal(seat)) else {
                continue;
            };
            if run.state != RunState::Running || self.skipped[seat.index()] {
                continue;
            }
            let wanted = self.wanted(seat);
            if self.children(parent).count() < wanted
                && let Ok(id) = self.reserve_child(parent)
            {
                self.direct.as_mut().unwrap().next_seat = match seat {
                    Seat::First => Seat::Second,
                    Seat::Second => Seat::First,
                };
                return self.dispatch_model(id);
            }
        }
        for seat in Seat::ALL {
            let Some((id, run)) = self.latest(Kind::Proposal(seat)) else {
                continue;
            };
            let plan = self.direct.as_ref().unwrap();
            if run.state == RunState::Running
                && !self.skipped[seat.index()]
                && !plan.dispatched.contains(&id)
                && self.children(id).count() >= self.wanted(seat)
                && self.children(id).all(|(_, child)| !child.active())
            {
                return self.dispatch_model(id);
            }
        }
        None
    }

    pub fn release_direct(&mut self, dispatch: &Dispatch) -> bool {
        if dispatch.job.is_none() {
            if self.launch(dispatch.id) {
                // The parent is now waiting for helper work or its own model request.
                self.direct
                    .as_mut()
                    .unwrap()
                    .dispatched
                    .remove(&dispatch.id);
                return true;
            }
            return false;
        }
        let eligible = self.direct.as_ref().is_some_and(|plan| {
            plan.dispatched.contains(&dispatch.id) && !plan.released.contains(&dispatch.id)
        }) && match self.runs.get(&dispatch.id) {
            Some(Run {
                kind: Kind::Proposal(seat),
                state: RunState::Running,
                revision,
                ..
            }) => !self.paused && self.revision == *revision && !self.skipped[seat.index()],
            _ => self.launch(dispatch.id),
        };
        if eligible {
            self.direct.as_mut().unwrap().released.insert(dispatch.id);
        }
        eligible
    }

    pub fn settle_direct(&mut self, id: RunId, reply: Reply) -> bool {
        let Some(plan) = self.direct.as_ref() else {
            return false;
        };
        if !self.runs.get(&id).is_some_and(Run::active) || plan.results.contains_key(&id) {
            return false;
        }
        if matches!(reply, Reply::Unknown(_)) {
            self.observe(id, RunState::Unknown);
            self.stop_direct();
        } else {
            let output = matches!(reply, Reply::Text(_)).then(|| OutputRef {
                item_key: id.to_string(),
            });
            self.finish(id, output, true);
        }
        self.direct.as_mut().unwrap().results.insert(id, reply);
        true
    }

    pub fn stop_direct(&mut self) {
        self.pause();
        let Some(plan) = &self.direct else { return };
        for (&id, run) in &mut self.runs {
            if matches!(
                run.state,
                RunState::Reserved | RunState::Running | RunState::AwaitingApproval
            ) {
                run.state = if plan.released.contains(&id) {
                    RunState::Stopping
                } else {
                    RunState::Finished
                };
            }
        }
    }

    fn dispatch_model(&mut self, id: RunId) -> Option<Dispatch> {
        let role = self.role(id, self.runs.get(&id)?.kind)?;
        let (seat, inputs) = match role {
            Role::Proposal(seat) => (
                seat,
                self.children(id)
                    .filter_map(|(child, run)| {
                        Some((seat, {
                            run.output.as_ref()?;
                            self.text(child)?.clone()
                        }))
                    })
                    .collect(),
            ),
            Role::Helper(seat, _) => (seat, Vec::new()),
            Role::Host => (
                Seat::First,
                Seat::ALL
                    .into_iter()
                    .filter_map(|seat| {
                        let (id, run) = self.latest(Kind::Proposal(seat))?;
                        run.output.as_ref()?;
                        Some((seat, self.text(id)?.clone()))
                    })
                    .collect(),
            ),
        };
        let plan = self.direct.as_mut()?;
        plan.dispatched.insert(id);
        Some(Dispatch {
            id,
            job: Some(Job {
                role,
                route: plan.routes[seat.index()].clone(),
                goal: self.goal.clone(),
                material: plan.material.clone(),
                inputs,
            }),
        })
    }

    fn latest(&self, kind: Kind) -> Option<(RunId, &Run)> {
        self.runs.iter().rev().find_map(|(&id, run)| {
            (run.kind == kind && run.revision == self.revision).then_some((id, run))
        })
    }

    fn children(&self, parent: RunId) -> impl Iterator<Item = (RunId, &Run)> {
        self.runs
            .iter()
            .filter_map(move |(&id, run)| (run.kind == Kind::Child(parent)).then_some((id, run)))
    }

    fn role(&self, id: RunId, kind: Kind) -> Option<Role> {
        Some(match kind {
            Kind::Proposal(seat) => Role::Proposal(seat),
            Kind::Host => Role::Host,
            Kind::Child(parent) => {
                let Kind::Proposal(seat) = self.runs.get(&parent)?.kind else {
                    return None;
                };
                Role::Helper(
                    seat,
                    self.children(parent).position(|(child, _)| child == id)?,
                )
            }
        })
    }

    fn wanted(&self, seat: Seat) -> usize {
        let Some(plan) = &self.direct else { return 0 };
        if self.child_limit == 0 || self.session_limits[seat.index()] == Some(0) {
            0
        } else {
            usize::from(plan.helpers[seat.index()])
        }
    }

    fn text(&self, id: RunId) -> Option<&Arc<str>> {
        match self.direct.as_ref()?.results.get(&id)? {
            Reply::Text(text) => Some(text),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;

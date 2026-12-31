//! Admission and restart recovery for a single discussion. The controller must
//! persist reservations before launch and validate adapter capabilities first.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub mod direct;

pub const MAX_CONCURRENT: usize = 4;
pub type RunId = u64;
pub type SessionId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Kind {
    Proposal(Seat),
    Host,
    Child(RunId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Seat {
    First,
    Second,
}

impl Seat {
    const ALL: [Self; 2] = [Self::First, Self::Second];

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Reserved,
    Running,
    AwaitingApproval,
    Stopping,
    Unknown,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChildControl {
    Disabled,
    Managed,
    Static(u8),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputRef {
    pub item_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Run {
    revision: u64,
    kind: Kind,
    session: SessionId,
    state: RunState,
    control: ChildControl,
    output: Option<OutputRef>,
}

impl Run {
    fn active(&self) -> bool {
        self.state != RunState::Finished
    }

    fn static_slots(&self) -> usize {
        match self.control {
            ChildControl::Static(quota) => usize::from(quota),
            _ => 0,
        }
    }

    fn child_slots(&self) -> usize {
        self.static_slots() + usize::from(matches!(self.kind, Kind::Child(_)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    InvalidDiscussion,
    Paused,
    WrongPhase,
    SessionBusy,
    ChildControlUnavailable,
    TotalLimit,
    DiscussionChildLimit,
    SessionChildLimit,
    IdExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Proposals,
    HostReady,
    HostRunning,
    Complete,
    Paused,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Discussion {
    workspace: PathBuf,
    goal: String,
    revision: u64,
    proposals: [SessionId; 2],
    host: SessionId,
    child_limit: u8,
    session_limits: [Option<u8>; 2],
    paused: bool,
    skipped: [bool; 2],
    next_run: RunId,
    runs: BTreeMap<RunId, Run>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direct: Option<direct::Plan>,
}

impl Discussion {
    pub fn new(
        workspace: PathBuf,
        goal: String,
        proposals: [SessionId; 2],
        host: SessionId,
    ) -> Result<Self, AdmissionError> {
        if goal.trim().is_empty()
            || !workspace.is_absolute()
            || proposals[0] == proposals[1]
            || proposals.contains(&host)
        {
            return Err(AdmissionError::InvalidDiscussion);
        }
        Ok(Self {
            workspace,
            goal,
            revision: 1,
            proposals,
            host,
            child_limit: 2,
            session_limits: [Some(1); 2],
            paused: false,
            skipped: [false; 2],
            next_run: 1,
            runs: BTreeMap::new(),
            direct: None,
        })
    }

    pub fn set_child_limits(&mut self, discussion: u8, seats: [Option<u8>; 2]) {
        self.child_limit = discussion;
        self.session_limits = seats;
    }

    pub fn usage(&self) -> (usize, usize) {
        self.runs
            .values()
            .filter(|run| run.active())
            .fold((0, 0), |(total, children), run| {
                (total + 1 + run.static_slots(), children + run.child_slots())
            })
    }

    pub fn phase(&self) -> Phase {
        if self.paused {
            return Phase::Paused;
        }
        if let Some(host) = self.current(Kind::Host) {
            if host.active() {
                return Phase::HostRunning;
            }
            if host.output.is_some() {
                return Phase::Complete;
            }
        }
        if Seat::ALL
            .into_iter()
            .all(|seat| self.skipped[seat.index()] || self.proposal_output(seat).is_some())
            && Seat::ALL
                .into_iter()
                .any(|seat| self.proposal_output(seat).is_some())
        {
            Phase::HostReady
        } else {
            Phase::Proposals
        }
    }

    pub fn proposal_output(&self, seat: Seat) -> Option<&OutputRef> {
        self.current(Kind::Proposal(seat))?.output.as_ref()
    }

    /// A skipped run still owns its slots until termination is confirmed.
    pub fn skip_proposal(&mut self, seat: Seat) -> bool {
        let other = if seat == Seat::First {
            Seat::Second
        } else {
            Seat::First
        };
        if self.phase() != Phase::Proposals
            || self.skipped[other.index()]
            || self.proposal_output(seat).is_some()
        {
            return false;
        }
        self.skipped[seat.index()] = true;
        true
    }

    pub fn reserve_proposal(
        &mut self,
        seat: Seat,
        control: ChildControl,
    ) -> Result<RunId, AdmissionError> {
        if self.paused {
            return Err(AdmissionError::Paused);
        }
        if self.phase() != Phase::Proposals
            || self.skipped[seat.index()]
            || self.proposal_output(seat).is_some()
        {
            return Err(AdmissionError::WrongPhase);
        }
        self.reserve(Kind::Proposal(seat), self.proposals[seat.index()], control)
    }

    pub fn reserve_host(&mut self) -> Result<RunId, AdmissionError> {
        if self.phase() != Phase::HostReady {
            return Err(AdmissionError::WrongPhase);
        }
        self.reserve(Kind::Host, self.host, ChildControl::Disabled)
    }

    pub fn reserve_child(&mut self, parent: RunId) -> Result<RunId, AdmissionError> {
        if self.paused {
            return Err(AdmissionError::Paused);
        }
        let Some(run) = self.runs.get(&parent) else {
            return Err(AdmissionError::ChildControlUnavailable);
        };
        let Kind::Proposal(seat) = run.kind else {
            return Err(AdmissionError::ChildControlUnavailable);
        };
        if run.control != ChildControl::Managed
            || run.revision != self.revision
            || run.state != RunState::Running
            || self.skipped[seat.index()]
        {
            return Err(AdmissionError::ChildControlUnavailable);
        }
        self.reserve(Kind::Child(parent), run.session, ChildControl::Disabled)
    }

    fn reserve(
        &mut self,
        kind: Kind,
        session: SessionId,
        control: ChildControl,
    ) -> Result<RunId, AdmissionError> {
        if !matches!(kind, Kind::Child(_))
            && self
                .runs
                .values()
                .any(|run| run.active() && run.session == session)
        {
            return Err(AdmissionError::SessionBusy);
        }
        let run = Run {
            revision: self.revision,
            kind,
            session,
            state: RunState::Reserved,
            control,
            output: None,
        };
        let (total, children) = self.usage();
        if total + 1 + run.static_slots() > MAX_CONCURRENT {
            return Err(AdmissionError::TotalLimit);
        }
        self.check_child_limits(&run, children, run.child_slots())?;
        let id = self.next_run;
        self.next_run = id.checked_add(1).ok_or(AdmissionError::IdExhausted)?;
        self.runs.insert(id, run);
        Ok(id)
    }

    fn check_child_limits(
        &self,
        run: &Run,
        children: usize,
        additional: usize,
    ) -> Result<(), AdmissionError> {
        if run.child_slots() == 0 {
            return Ok(());
        }
        if children + additional > usize::from(self.child_limit) {
            return Err(AdmissionError::DiscussionChildLimit);
        }
        let seat = self
            .proposals
            .iter()
            .position(|id| *id == run.session)
            .ok_or(AdmissionError::ChildControlUnavailable)?;
        let limit = self.session_limits[seat].unwrap_or(self.child_limit);
        let used: usize = self
            .runs
            .values()
            .filter(|other| other.active() && run.session == other.session)
            .map(Run::child_slots)
            .sum();
        if used + additional > usize::from(limit) {
            return Err(AdmissionError::SessionChildLimit);
        }
        Ok(())
    }

    /// Called once after the confirmed save and before starting the adapter.
    pub fn launch(&mut self, id: RunId) -> bool {
        let Some(run) = self.runs.get(&id) else {
            return false;
        };
        if self.paused
            || run.revision != self.revision
            || run.state != RunState::Reserved
            || self.check_child_limits(run, self.usage().1, 0).is_err()
        {
            return false;
        }
        let eligible = match run.kind {
            Kind::Proposal(seat) => !self.skipped[seat.index()],
            Kind::Host => true,
            Kind::Child(id) => self.runs.get(&id).is_some_and(|parent| {
                matches!(parent.kind, Kind::Proposal(seat) if !self.skipped[seat.index()])
                    && parent.state == RunState::Running
            }),
        };
        if eligible {
            self.runs.get_mut(&id).unwrap().state = RunState::Running;
        }
        eligible
    }

    pub fn observe(&mut self, id: RunId, state: RunState) -> bool {
        let Some(run) = self.runs.get_mut(&id) else {
            return false;
        };
        if !matches!(
            (run.state, state),
            (
                RunState::Running | RunState::AwaitingApproval,
                RunState::Running
                    | RunState::AwaitingApproval
                    | RunState::Stopping
                    | RunState::Unknown
            ) | (RunState::Stopping, RunState::Unknown)
        ) {
            return false;
        }
        run.state = state;
        true
    }

    /// Requires proof the run ended or never launched. Static reservations also
    /// require proof native children cannot start or remain active.
    pub fn finish(
        &mut self,
        id: RunId,
        output: Option<OutputRef>,
        static_children_ended: bool,
    ) -> bool {
        let Some(run) = self.runs.get_mut(&id) else {
            return false;
        };
        if !run.active() || (run.static_slots() > 0 && !static_children_ended) {
            return false;
        }
        if !self.paused
            && run.revision == self.revision
            && run.state == RunState::Running
            && !matches!(run.kind, Kind::Proposal(seat) if self.skipped[seat.index()])
        {
            run.output = output;
        }
        run.state = RunState::Finished;
        true
    }

    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) -> bool {
        if self.runs.values().any(|run| {
            matches!(
                run.state,
                RunState::Unknown | RunState::Stopping | RunState::Reserved
            )
        }) {
            return false;
        }
        self.paused = false;
        true
    }

    pub fn revise(&mut self, goal: String) -> Result<(), AdmissionError> {
        if goal.trim().is_empty() {
            return Err(AdmissionError::InvalidDiscussion);
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(AdmissionError::IdExhausted)?;
        self.goal = goal;
        self.skipped = [false; 2];
        Ok(())
    }

    pub fn recover(&mut self) {
        // On restart a reservation may have launched after its save receipt.
        // Restoring any phase must not cause a new dispatch.
        if self.direct.is_some() && self.phase() == Phase::Complete && self.usage().0 == 0 {
            return;
        }
        self.paused = true;
        for (&id, run) in self.runs.iter_mut().filter(|(_, run)| run.active()) {
            // An HTTP call could only start after its own dispatch intent was saved.
            // A reserved proposal has only reached the local parent gate.
            run.state = if self.direct.as_ref().is_some_and(|plan| {
                !plan.has_dispatch_intent(id)
                    || matches!(run.kind, Kind::Proposal(_)) && run.state == RunState::Reserved
            }) {
                RunState::Finished
            } else {
                RunState::Unknown
            };
        }
    }

    fn current(&self, kind: Kind) -> Option<&Run> {
        self.runs
            .values()
            .rev()
            .find(|run| run.revision == self.revision && run.kind == kind)
    }
}

#[cfg(test)]
mod tests;

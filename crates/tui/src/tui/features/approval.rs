use super::super::backend::{Command, Reply, Request};
use super::super::interaction::{Action, Activation, Row, View};
use super::{Presenter, Transition};
use otto_core::approval::Request as ApprovalRequest;

const NETWORK_SESSION: &str = "network_session";
const NETWORK_ALWAYS: &str = "network_always";

pub(crate) struct Approval {
    pub id: String,
    title: String,
    details: String,
    revision: Option<u64>,
    pending: bool,
    outcome: String,
    local: bool,
    network_options: Vec<&'static str>,
}

impl Approval {
    pub fn shared(request: &ApprovalRequest, local: bool) -> Self {
        let pending = request.is_human_pending();
        let mut details = super::super::approval_display::full_record(request);
        let mut network_options = Vec::new();
        if local && pending {
            for id in [NETWORK_SESSION, NETWORK_ALWAYS] {
                if request.options.iter().any(|choice| choice.id == id) {
                    network_options.push(id);
                }
            }
            if !network_options.is_empty() {
                if let Some(destination) = network_destination(request) {
                    let mut intro = format!("Network destination: {destination}\n");
                    if network_options.contains(&NETWORK_SESSION) {
                        intro.push_str(
                            "Session: Allow this exact destination for the current session only.\n",
                        );
                    }
                    if network_options.contains(&NETWORK_ALWAYS) {
                        intro.push_str("Always: Save this exact destination to your user config for all sessions.\n");
                    }
                    details = format!("{intro}\n{details}");
                } else {
                    network_options.clear();
                }
            }
        }
        Self {
            id: request.id.clone(),
            title: request.title.clone(),
            details,
            revision: Some(request.revision),
            pending,
            local,
            network_options,
            outcome: format!(
                "{} · {}{}",
                match request.state {
                    otto_core::approval::State::Pending if !request.is_human_pending() =>
                        "Reviewing",
                    otto_core::approval::State::Pending => "Waiting for a decision",
                    otto_core::approval::State::Approved => "Approved",
                    otto_core::approval::State::Rejected => "Rejected",
                    otto_core::approval::State::Withdrawn => "Withdrawn",
                    otto_core::approval::State::Expired => "Expired",
                    otto_core::approval::State::Superseded => "Superseded",
                },
                match request.application {
                    otto_core::approval::ApplicationState::NotRequired => "No further application",
                    otto_core::approval::ApplicationState::NotStarted => "Waiting to apply",
                    otto_core::approval::ApplicationState::Applying => "Applying",
                    otto_core::approval::ApplicationState::Applied => "Applied",
                    otto_core::approval::ApplicationState::Failed => "Application failed",
                    otto_core::approval::ApplicationState::Unknown => "Outcome unknown",
                },
                if request.application_error.is_empty() {
                    String::new()
                } else {
                    format!("\n{}", request.application_error)
                }
            ),
        }
    }

    pub fn legacy(id: String, command: String, reason: String, read_path: String) -> Self {
        Self {
            id,
            title: "Permission approval".into(),
            details: format!(
                "Command: {command}\n\nReason: {reason}{}",
                if read_path.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\n\nPermanently allow reading: {read_path}\nSaved to read_paths; commands remain sandboxed."
                    )
                }
            ),
            revision: None,
            pending: true,
            outcome: String::new(),
            local: false,
            network_options: Vec::new(),
        }
    }
}

fn network_destination(request: &ApprovalRequest) -> Option<String> {
    let details: serde_json::Value = serde_json::from_str(&request.subject.details).ok()?;
    let destination = details.get("network_destination")?.as_str()?;
    otto_sandbox::network::valid_destination(destination).then(|| destination.to_owned())
}

impl Presenter for Approval {
    fn key(&self) -> String {
        format!("approval:{}", self.id)
    }
    fn view(&self) -> View {
        View {
            title: self.title.clone(),
            description: self.outcome.clone(),
            document: self.details.clone(),
            actions: if self.pending {
                vec![
                    Action {
                        id: "allow".into(),
                        label: if self.network_options.is_empty() {
                            "Approve"
                        } else {
                            "Approve once"
                        }
                        .into(),
                        enabled: self.pending,
                        shortcut: Some('y'),
                        ..Default::default()
                    },
                    Action {
                        id: "deny".into(),
                        label: "Deny".into(),
                        enabled: self.pending,
                        shortcut: Some('n'),
                        ..Default::default()
                    },
                ]
                .into_iter()
                .chain(self.network_options.iter().map(|&id| {
                    let (label, shortcut) = if id == NETWORK_SESSION {
                        ("Session", 's')
                    } else {
                        ("Always", 'a')
                    };
                    Action {
                        id: id.into(),
                        label: label.into(),
                        enabled: true,
                        shortcut: Some(shortcut),
                        ..Default::default()
                    }
                }))
                .collect()
            } else {
                Vec::new()
            },
            approval_escape_hint: Some(if self.pending {
                "Esc hides; still pending".into()
            } else {
                "Esc closes".into()
            }),
            default_action: self.pending.then(|| "allow".into()),
            ..Default::default()
        }
    }
    fn activate(&mut self, activation: Activation) -> Transition {
        let Activation::Action { id, .. } = activation else {
            return Transition::Stay;
        };
        if !self.pending {
            return Transition::Stay;
        }
        if self.network_options.contains(&id.as_str())
            && let Some(revision) = self.revision
        {
            return Transition::Request(Request::Command(Command::NetworkDecision {
                id: self.id.clone(),
                revision,
                option: id,
            }));
        }
        if !matches!(id.as_str(), "allow" | "deny") {
            return Transition::Stay;
        }
        if self.revision.is_none() {
            return Transition::Request(Request::Command(if id == "allow" {
                Command::Approve(self.id.clone())
            } else {
                Command::Deny(self.id.clone())
            }));
        }
        Transition::Request(Request::Command(Command::DecideApproval {
            id: self.id.clone(),
            allow: id == "allow",
            feedback: String::new(),
            revision: self.revision,
        }))
    }
    fn receive(&mut self, reply: Reply) -> Transition {
        match reply {
            Reply::Operation { .. } => return Transition::Close,
            Reply::ApprovalSnapshot(snapshot) => {
                if let Some(request) = snapshot
                    .requests
                    .iter()
                    .find(|request| request.id == self.id)
                {
                    *self = Self::shared(request, self.local);
                }
            }
            _ => {}
        }
        Transition::Stay
    }
}

#[derive(Default)]
pub(crate) struct Approvals {
    requests: Vec<ApprovalRequest>,
    counts: otto_approval::ApprovalCounts,
    loaded: bool,
    local: bool,
}

impl Approvals {
    pub fn new(local: bool) -> Self {
        Self {
            local,
            ..Self::default()
        }
    }
}

impl Presenter for Approvals {
    fn key(&self) -> String {
        "approvals".into()
    }
    fn view(&self) -> View {
        View {
            collection: true,
            title: "Approvals".into(),
            description: format!(
                "{} human pending · {} reviewing · {} application failed",
                self.counts.human_pending, self.counts.reviewing, self.counts.application_failed
            ),
            loading: !self.loaded,
            rows: self
                .requests
                .iter()
                .map(|r| Row {
                    id: r.id.clone(),
                    cells: vec![r.title.clone()],
                    detail: format!(
                        "{:?} · {}",
                        r.state,
                        r.review
                            .as_ref()
                            .and_then(|review| review.assessment.as_ref())
                            .map(|assessment| assessment.reason.as_str())
                            .unwrap_or(&r.reason)
                    ),
                })
                .collect(),
            ..Default::default()
        }
    }
    fn activate(&mut self, activation: Activation) -> Transition {
        if let Activation::Open(id) = activation
            && let Some(request) = self.requests.iter().find(|r| r.id == id)
        {
            if request.state == otto_core::approval::State::Pending && !request.is_human_pending() {
                return Transition::Push(Box::new(super::Document {
                    key: format!("review:{}", request.id),
                    title: "Review in progress".into(),
                    text: format!("{}\n{}", request.title, request.subject.details),
                }));
            }
            return Transition::Push(Box::new(Approval::shared(request, self.local)));
        }
        Transition::Stay
    }
    fn receive(&mut self, reply: Reply) -> Transition {
        if let Reply::ApprovalActivity(activity) = reply {
            self.requests = activity.requests;
            self.requests.extend(activity.reviewing);
            self.requests.extend(activity.recent_decisions);
            self.counts = activity.counts;
            self.loaded = true;
        }
        Transition::Stay
    }
    fn periodic(&self) -> bool {
        true
    }
    fn refresh(&self) -> Option<Request> {
        Some(Request::ApprovalActivity)
    }
}

#[cfg(test)]
mod presenter_tests;

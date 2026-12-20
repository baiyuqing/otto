//! Read-only projections of current context and transcript, never request history.
use super::{Document, Presenter, Transition, context::Context};
use crate::tui::backend::{Reply, Request};
use crate::tui::entries::{Entry, EntryKind};
use crate::tui::interaction::{Activation, InspectorHeader, Row, View};

pub(crate) struct Inspector {
    context: Context,
    timeline: bool,
    rows: Vec<Row>,
}

impl Inspector {
    pub(crate) fn new(entries: &[Entry]) -> Self {
        let mut inspector = Self {
            context: Context::for_inspector(),
            timeline: false,
            rows: Vec::new(),
        };
        inspector.transcript(entries);
        inspector
    }
}

impl Presenter for Inspector {
    fn key(&self) -> String {
        "session-inspector".into()
    }
    fn flow_key(&self) -> String {
        self.key()
    }
    fn transcript(&mut self, entries: &[Entry]) {
        let mut turn = 0;
        self.rows.clear();
        for (index, entry) in entries.iter().enumerate() {
            if entry.kind == Some(EntryKind::User) {
                turn += 1;
            }
            let kind = match entry.kind {
                Some(EntryKind::User) => "User",
                Some(EntryKind::Assistant) => "Assistant",
                Some(EntryKind::Reasoning) => "Reasoning",
                Some(EntryKind::Tool) => "Tool call",
                Some(EntryKind::Compaction) => "Compaction",
                Some(EntryKind::Error) => "Error",
                Some(EntryKind::LocalCommand) => "Local command",
                _ => "System",
            };
            let tool = entry.kind == Some(EntryKind::Tool);
            self.rows.push(Row {
                id: format!("entry:{index}"),
                cells: vec![
                    turn.to_string(),
                    kind.into(),
                    if tool {
                        entry.tool_name.clone()
                    } else {
                        entry.raw.lines().next().unwrap_or("").into()
                    },
                ],
                detail: if tool {
                    format!("{}\n{}", entry.tool_name, entry.tool_args)
                } else {
                    entry.raw.clone()
                },
            });
            if tool && (entry.tool_done || !entry.tool_output.is_empty()) {
                self.rows.push(Row {
                    id: format!("result:{index}"),
                    cells: vec![
                        turn.to_string(),
                        if entry.tool_error {
                            "Tool error"
                        } else {
                            "Tool result"
                        }
                        .into(),
                        entry.tool_name.clone(),
                    ],
                    detail: entry.tool_output.clone(),
                });
            }
        }
    }
    fn view(&self) -> View {
        let mut view = if self.timeline {
            View {
                title: "Timeline".into(),
                description: "Current transcript order · not historical provider requests".into(),
                columns: vec!["Turn".into(), "Kind".into(), "Entry".into()],
                rows: self.rows.clone(),
                collection: true,
                document: if self.rows.is_empty() {
                    "No transcript entries yet.".into()
                } else {
                    String::new()
                },
                ..View::default()
            }
        } else {
            self.context.view()
        };
        view.inspector = Some(InspectorHeader {
            timeline: self.timeline,
            segments: if self.timeline {
                Vec::new()
            } else {
                self.context.token_segments()
            },
        });
        if !self.timeline {
            for row in &mut view.rows {
                if let Some(document) = self.context.preview(&row.id) {
                    row.detail = document.text;
                }
            }
        }
        view
    }
    fn activate(&mut self, activation: Activation) -> Transition {
        if matches!(&activation, Activation::Action { id, .. } if id == "inspector:tab") {
            self.timeline = !self.timeline;
            return Transition::Stay;
        }
        let transition = if self.timeline {
            match activation {
                Activation::Open(id) => {
                    self.rows
                        .iter()
                        .find(|row| row.id == id)
                        .map_or(Transition::Stay, |row| {
                            Transition::Push(Box::new(Document {
                                key: "session-inspector:detail".into(),
                                title: row.cells.join(" · "),
                                text: row.detail.clone(),
                            }))
                        })
                }
                _ => Transition::Stay,
            }
        } else {
            self.context.activate(activation)
        };
        match transition {
            Transition::Push(presenter) => Transition::Push(Box::new(Detail(presenter))),
            other => other,
        }
    }
    fn receive(&mut self, reply: Reply) -> Transition {
        self.context.receive(reply)
    }
    fn refresh(&self) -> Option<Request> {
        self.context.refresh()
    }
}

struct Detail(Box<dyn Presenter>);
impl Presenter for Detail {
    fn key(&self) -> String {
        self.0.key()
    }
    fn flow_key(&self) -> String {
        "session-inspector".into()
    }
    fn view(&self) -> View {
        self.0.view()
    }
    fn activate(&mut self, activation: Activation) -> Transition {
        self.0.activate(activation)
    }
    fn receive(&mut self, reply: Reply) -> Transition {
        self.0.receive(reply)
    }
}

#[cfg(test)]
mod timeline_tests;

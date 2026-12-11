//! Local read-only view of current inventory and evidence from the last send.

use super::super::backend::{Reply, Request, WorkspaceMemoryReply};
use super::super::interaction::{Action, Activation, Row, View};
use super::context::{Context, clock};
use super::{Presenter, Transition};
use otto_runtime::app::workspace_memory::WorkspaceMemoryPage;

const CONTEXT_HINT: &str = "[c] /context: repo instructions, not memory";
const NO_RECENT: &str =
    "No recent sent request is available for this session. Evidence is not restored after restart.";
const METADATA_LIMIT: usize = 256;
const TEXT_LIMIT: usize = 4096;

#[derive(Default, Clone, Copy)]
enum Tab {
    #[default]
    Project,
    Recent,
}

#[derive(Default)]
pub(super) struct WorkspaceMemory {
    tab: Tab,
    page: Option<WorkspaceMemoryPage>,
    page_index: usize,
    query_available: bool,
    loading: bool,
    error: Option<&'static str>,
}

impl WorkspaceMemory {
    fn load(&mut self, cursor: Option<String>) -> Request {
        self.page = None;
        self.query_available = false;
        self.loading = true;
        self.error = None;
        Request::WorkspaceMemoryPage(cursor)
    }

    fn project(&self, page: &WorkspaceMemoryPage, view: &mut View) {
        let unavailable = match page.inventory_state.as_str() {
            "ready" => None,
            "disabled" => {
                Some("Memory is disabled. Enable memory for this workspace to inspect records.")
            }
            "unsupported" => Some("This memory backend does not provide project inventory."),
            "unavailable" => Some("Project inventory is unavailable. Press r to refresh."),
            _ => Some("Project inventory state is unknown. Press r to refresh."),
        };
        if let Some(reason) = unavailable {
            view.document = reason.into();
            return;
        }
        let compared = page.recent.as_ref().map_or_else(
            || "No recent request to compare.".into(),
            |recent| {
                format!(
                    "Compared with this session's request at {}.",
                    clock(recent.sent_at)
                )
            },
        );
        view.document = if page.rows.is_empty() && page.hidden_rows == 0 {
            format!("No active project records on this page.\n{compared}")
        } else {
            let next = if page.next_cursor.is_some() {
                " · more available"
            } else {
                ""
            };
            format!(
                "Page {}: {} loaded{next} · Enter: verify selected record\n{compared}",
                self.page_index.saturating_add(1),
                page.rows.len()
            )
        };
        if page.hidden_rows > 0 {
            view.document.push_str(&format!(
                "\n{} record references hidden for privacy.",
                page.hidden_rows
            ));
        }
        view.rows = page
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| Row {
                id: index.to_string(),
                cells: vec![
                    format!("{} · rev {}", metadata(&row.label), metadata(&row.revision)),
                    format!("Recent: {}", metadata(&row.status)),
                ],
                detail: String::new(),
            })
            .collect();
    }

    fn recent(&self, page: &WorkspaceMemoryPage, view: &mut View) {
        let Some(recent) = &page.recent else {
            view.document = NO_RECENT.into();
            return;
        };
        let position = recent.position.map_or_else(
            || "Memory position in sent /context: not verified".into(),
            |position| {
                format!(
                    "Memory position in sent /context: #{}",
                    u64::from(position) + 1
                )
            },
        );
        let query = if self.query_available {
            "[q] Reveal the input supplied to the memory backend."
        } else {
            "No backend recall query is available to reveal."
        };
        view.document = format!(
            "Sent at {} in this session.\nRecall strategy: {}\n{}\n{position}\n{query}\nSent does not mean the model followed it.",
            clock(recent.sent_at),
            metadata(&page.strategy),
            metadata(&recent.summary),
        );
        for status in &recent.rows {
            view.document.push_str("\n• ");
            view.document.push_str(&metadata(status));
        }
    }
}

impl Presenter for WorkspaceMemory {
    fn key(&self) -> String {
        "workspace-memory".into()
    }

    fn start(&mut self) -> Option<Request> {
        Some(self.load(None))
    }

    fn view(&self) -> View {
        let mut view = View {
            title: match self.tab {
                Tab::Project => "Project memory".into(),
                Tab::Recent => "Most recent sent request".into(),
            },
            notice: Some(CONTEXT_HINT.into()),
            wrap_rows: true,
            loading: self.loading,
            document: self.error.unwrap_or_default().into(),
            actions: vec![
                match self.tab {
                    Tab::Project => action("switch", "Sent", 'v', true),
                    Tab::Recent => action("switch", "Project", 'v', true),
                },
                action("refresh", "Refresh", 'r', true),
                match self.tab {
                    Tab::Project => action(
                        "next",
                        "Next",
                        'n',
                        self.page.as_ref().is_some_and(|page| {
                            page.inventory_state == "ready" && page.next_cursor.is_some()
                        }),
                    ),
                    Tab::Recent => action("query", "Query", 'q', self.query_available),
                },
                action("context", "/context", 'c', true),
            ],
            ..Default::default()
        };
        if let Some(page) = &self.page {
            match self.tab {
                Tab::Project => self.project(page, &mut view),
                Tab::Recent => self.recent(page, &mut view),
            }
            let scope = if page.scope.is_empty() {
                "unavailable".into()
            } else {
                metadata(&page.scope)
            };
            view.document = format!("Scope: {scope}\n{}", view.document);
        }
        view
    }

    fn activate(&mut self, activation: Activation) -> Transition {
        match activation {
            Activation::Open(index) if matches!(self.tab, Tab::Project) => {
                let row = index.parse::<usize>().ok().and_then(|index| {
                    self.page
                        .as_ref()
                        .filter(|p| p.inventory_state == "ready")?
                        .rows
                        .get(index)
                });
                if let Some(row) = row {
                    return reveal(
                        DisclosureKind::Record,
                        Request::WorkspaceMemoryDetail {
                            id: row.id.clone(),
                            revision: row.revision.clone(),
                        },
                    );
                }
            }
            Activation::Action { id, .. } => match id.as_str() {
                "switch" => {
                    self.tab = match self.tab {
                        Tab::Project => Tab::Recent,
                        Tab::Recent => Tab::Project,
                    };
                }
                "refresh" => {
                    self.page_index = 0;
                    return Transition::Request(self.load(None));
                }
                "next" if matches!(self.tab, Tab::Project) => {
                    if let Some(cursor) = self
                        .page
                        .as_mut()
                        .filter(|page| page.inventory_state == "ready")
                        .and_then(|page| page.next_cursor.take())
                    {
                        self.page_index = self.page_index.saturating_add(1);
                        return Transition::Request(self.load(Some(cursor)));
                    }
                }
                "query" if matches!(self.tab, Tab::Recent) && self.query_available => {
                    if let Some(recent) = self.page.as_ref().and_then(|page| page.recent.as_ref()) {
                        return reveal(
                            DisclosureKind::Query,
                            Request::WorkspaceMemoryQuery {
                                sent_at: recent.sent_at,
                            },
                        );
                    }
                }
                "context" => return Transition::Push(Box::new(Context::new())),
                _ => {}
            },
            _ => {}
        }
        Transition::Stay
    }

    fn receive(&mut self, reply: Reply) -> Transition {
        if let Reply::WorkspaceMemory(reply) = reply {
            self.loading = false;
            match reply {
                WorkspaceMemoryReply::Page {
                    page,
                    query_available,
                } => {
                    self.page = Some(page);
                    self.query_available = query_available;
                }
                WorkspaceMemoryReply::Unavailable(message) => self.error = Some(message),
                WorkspaceMemoryReply::Text(_) => {}
            }
        }
        Transition::Stay
    }
}

fn action(id: &str, label: &str, shortcut: char, enabled: bool) -> Action {
    Action {
        id: id.into(),
        label: label.into(),
        enabled,
        shortcut: Some(shortcut),
        ..Default::default()
    }
}

#[derive(Clone, Copy)]
enum DisclosureKind {
    Record,
    Query,
}

/// The disclosure has its own ticket and no retry cache. Escape drops it before
/// another row, refresh or reopen can be selected; late replies cannot reopen it.
struct Disclosure {
    kind: DisclosureKind,
    request: Option<Request>,
    text: Option<String>,
}

fn reveal(kind: DisclosureKind, request: Request) -> Transition {
    Transition::Push(Box::new(Disclosure {
        kind,
        request: Some(request),
        text: None,
    }))
}

impl Presenter for Disclosure {
    fn key(&self) -> String {
        "workspace-memory-disclosure".into()
    }

    fn view(&self) -> View {
        View {
            title: match self.kind {
                DisclosureKind::Record => "Memory record".into(),
                DisclosureKind::Query => "Recall query".into(),
            },
            notice: Some(match self.kind {
                DisclosureKind::Record => "Current revision only · Esc to hide".into(),
                DisclosureKind::Query => {
                    "Input supplied to the backend; not proof of a keyword search".into()
                }
            }),
            document: self.text.clone().unwrap_or_default(),
            loading: self.text.is_none(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: Activation) -> Transition {
        Transition::Stay
    }

    fn start(&mut self) -> Option<Request> {
        self.request.take()
    }

    fn receive(&mut self, reply: Reply) -> Transition {
        if let Reply::WorkspaceMemory(reply) = reply {
            self.text = Some(match reply {
                WorkspaceMemoryReply::Text(Some(text)) => bounded(&text, TEXT_LIMIT, true),
                WorkspaceMemoryReply::Text(None) => match self.kind {
                    DisclosureKind::Record => "This revision is no longer verifiable as current and active. Go back and refresh.".into(),
                    DisclosureKind::Query => "This request's query is no longer available. Go back and refresh.".into(),
                },
                WorkspaceMemoryReply::Unavailable(message) => message.into(),
                WorkspaceMemoryReply::Page { .. } => return Transition::Stay,
            });
        }
        Transition::Stay
    }
}

fn metadata(text: &str) -> String {
    bounded(text, METADATA_LIMIT, false)
}

// The widget escapes terminal control bytes. Strip bidirectional overrides and
// normalize metadata to a single logical line before it reaches the widget.
fn bounded(text: &str, limit: usize, multiline: bool) -> String {
    let mut chars = text.chars();
    let mut display = (&mut chars)
        .take(limit)
        .map(|c| match c {
            '\u{061c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => '�',
            '\r' | '\n' | '\t' | '\u{2028}' | '\u{2029}' if !multiline => ' ',
            _ => c,
        })
        .collect::<String>();
    if chars.next().is_some() {
        display.push_str(if multiline {
            "\n[Preview truncated]"
        } else {
            "…"
        });
    }
    display
}

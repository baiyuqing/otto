//! Additive request tree for `/context`; Inspector retains its original projection.
use otto_agent::context_exclusion::ExcludedItem;
use otto_agent::context_report::PromptPartKind;

use super::*;

struct Node {
    label: String,
    tokens: i64,
    target: Option<(usize, Option<usize>)>,
    children: Vec<Node>,
    outside_total: bool,
}

impl Node {
    fn group(label: impl Into<String>, children: Vec<Self>) -> Self {
        Self {
            label: label.into(),
            tokens: children.iter().map(|n| n.tokens).sum(),
            target: None,
            children,
            outside_total: false,
        }
    }

    fn leaf(section: usize, index: Option<usize>, label: String, tokens: i64) -> Self {
        Self {
            label,
            tokens: tokens.max(0),
            target: Some((section, index)),
            children: vec![],
            outside_total: false,
        }
    }

    fn size(&self) -> usize {
        1 + self.children.iter().map(Self::size).sum::<usize>()
    }

    fn rows(
        &self,
        id: usize,
        selected: Option<usize>,
        rows: &mut Vec<Row>,
        depth: usize,
        request_total: Option<i64>,
    ) {
        let indent = "  ".repeat(depth);
        let share = request_total.map_or_else(
            || "—".into(),
            |total| {
                format!(
                    "{}%",
                    if total > 0 {
                        self.tokens.saturating_mul(100) / total
                    } else {
                        0
                    }
                )
            },
        );
        if let Some((section, index)) = self.target {
            rows.push(Row {
                id: serde_json::to_string(&(
                    if index.is_some() {
                        "item"
                    } else {
                        "unavailable"
                    },
                    section,
                    index,
                ))
                .unwrap(),
                cells: vec![
                    format!("{indent}↗ {}", self.label),
                    format_token_count(self.tokens),
                    share,
                ],
                detail: "Enter: view explanation and original content".into(),
            });
            return;
        }
        let expanded = selected.is_some_and(|selected| (id..id + self.size()).contains(&selected));
        rows.push(Row {
            id: serde_json::to_string(&("group", id, None::<usize>)).unwrap(),
            cells: vec![
                format!(
                    "{indent}{} {}",
                    if expanded { "▾" } else { "▸" },
                    self.label
                ),
                format_token_count(self.tokens),
                share,
            ],
            detail: if expanded {
                "Enter: collapse"
            } else {
                "Enter: expand"
            }
            .into(),
        });
        if expanded {
            let mut next = id + 1;
            for child in &self.children {
                child.rows(next, selected, rows, depth + 1, request_total);
                next += child.size();
            }
        }
    }

    fn parent_of(&self, id: usize, target: usize, parent: Option<usize>) -> Option<usize> {
        if id == target {
            return parent;
        }
        let mut next = id + 1;
        for child in &self.children {
            if (next..next + child.size()).contains(&target) {
                return child.parent_of(next, target, Some(id));
            }
            next += child.size();
        }
        None
    }
}

impl Context {
    fn hierarchy(&self) -> Vec<Node> {
        let mut system = Vec::new();
        let mut tools = Vec::new();
        let mut others = Vec::new();
        let mut references = Vec::new();
        for (si, section) in self.sections().iter().enumerate() {
            let mut leaves = Vec::new();
            for (ii, item) in section.items.iter().enumerate() {
                let leaf = Node::leaf(si, Some(ii), item.label.clone(), item.tokens);
                if section.kind == SectionKind::Memory && item.position.is_none() {
                    references.push(leaf);
                } else {
                    leaves.push(leaf);
                }
            }
            let remainder =
                section.tokens.max(0) - section.items.iter().map(|i| i.tokens.max(0)).sum::<i64>();
            if remainder > 0 || section.items.is_empty() {
                leaves.push(Node::leaf(
                    si,
                    None,
                    "Content unavailable in report".into(),
                    remainder,
                ));
            }
            match section.kind {
                SectionKind::SystemPrompt => {
                    let kinds = [
                        Some(PromptPartKind::CoreInstructions),
                        Some(PromptPartKind::WorkspaceInstructions),
                        Some(PromptPartKind::CapabilityContext),
                        Some(PromptPartKind::SubagentModels),
                        Some(PromptPartKind::Environment),
                        Some(PromptPartKind::Skills),
                        Some(PromptPartKind::Agents),
                        Some(PromptPartKind::DocumentEnd),
                        None,
                    ];
                    for kind in kinds {
                        let mut category = Vec::new();
                        let mut rest = Vec::new();
                        for leaf in leaves {
                            let actual = leaf
                                .target
                                .and_then(|(_, ii)| ii)
                                .and_then(|ii| section.items[ii].prompt_kind);
                            if actual == kind {
                                category.push(leaf);
                            } else {
                                rest.push(leaf);
                            }
                        }
                        leaves = rest;
                        if !category.is_empty() {
                            system.push(Node::group(
                                kind.map_or("Other / unattributed prompt", PromptPartKind::label),
                                category,
                            ));
                        }
                    }
                }
                SectionKind::Tools | SectionKind::McpTools => tools.push(Node::group(
                    if section.kind == SectionKind::Tools {
                        "Built-in tools"
                    } else {
                        "MCP tools"
                    },
                    leaves,
                )),
                _ if !leaves.is_empty() => others.push(Node::group(
                    section_name(section.kind, leaves.len(), self.basis),
                    leaves,
                )),
                _ => {}
            }
        }
        let mut roots = Vec::new();
        if !system.is_empty() {
            roots.push(Node::group("System prompt", system));
        }
        if !tools.is_empty() {
            roots.push(Node::group("Tool definitions", tools));
        }
        roots.extend(others);
        if !references.is_empty() {
            let mut reference = Node::group(
                "Previous-turn memory reference — outside total; next recall unknown",
                references,
            );
            reference.outside_total = true;
            roots.push(reference);
        }
        roots
    }

    fn reference_tokens(&self) -> i64 {
        self.sections()
            .iter()
            .filter(|s| s.kind == SectionKind::Memory)
            .flat_map(|s| &s.items)
            .filter(|i| i.position.is_none())
            .map(|i| i.tokens.max(0))
            .sum()
    }

    pub(super) fn hierarchy_title(&self, report: &ContextReport) -> String {
        let total: i64 =
            self.sections().iter().map(|s| s.tokens.max(0)).sum::<i64>() - self.reference_tokens();
        format!(
            "Context {} · request section estimate ~{} tokens{}",
            report.model,
            format_token_count(total),
            if report.estimate_complete {
                " (not usage)"
            } else {
                " (partial; opaque prefix unavailable; not usage)"
            }
        )
    }

    pub(super) fn hierarchy_notice(&self, report: &ContextReport) -> String {
        let basis = match (self.basis, &report.last_sent) {
            (Basis::LastSent, Some(sent)) => format!("Last sent request · {}", clock(sent.sent_at)),
            _ => "Projected next request · next-turn memory recall unknown".into(),
        };
        format!(
            "{basis} · previous-turn memory references and excluded history are not part of the total"
        )
    }

    pub(super) fn hierarchy_rows(&self, expanded: Expanded) -> Vec<Row> {
        let selected = if let Expanded::Hierarchy(id) = expanded {
            Some(id)
        } else {
            None
        };
        let mut rows = Vec::new();
        let mut id = 0;
        let total =
            self.sections().iter().map(|s| s.tokens.max(0)).sum::<i64>() - self.reference_tokens();
        for node in self.hierarchy() {
            let request_total = (!node.outside_total).then_some(total);
            node.rows(id, selected, &mut rows, 0, request_total);
            id += node.size();
        }
        if let Some(excluded) = self.not_in_request() {
            let mut row = excluded::section_row(excluded);
            row.cells[0] = format!(
                "{} Excluded history — outside total ({})",
                if expanded == Expanded::NotInRequest {
                    "▾"
                } else {
                    "▸"
                },
                excluded.items.len()
            );
            rows.push(row);
            if expanded == Expanded::NotInRequest {
                rows.extend(excluded::item_rows(excluded).into_iter().map(|mut row| {
                    row.cells[0] = format!("  ↗ {}", row.cells[0]);
                    row.detail = format!(
                        "{} · Enter: view exclusion explanation and original text",
                        row.cells[2]
                    );
                    row.cells[2] = "—".into();
                    row
                }));
            }
        }
        rows
    }

    pub(super) fn toggle_hierarchy(&mut self, id: usize) {
        let selected = match self.mode {
            Mode::Browse(Layout::BySection {
                expanded: Expanded::Hierarchy(id),
            }) => Some(id),
            _ => None,
        };
        let is_open = self
            .hierarchy_rows(selected.map_or(Expanded::Nothing, Expanded::Hierarchy))
            .iter()
            .any(|row| {
                row.id == serde_json::to_string(&("group", id, None::<usize>)).unwrap()
                    && row.cells[0].contains('▾')
            });
        let mut next = 0;
        let mut target = Some(id);
        for node in self.hierarchy() {
            if (next..next + node.size()).contains(&id) && is_open {
                target = node.parent_of(next, id, None);
                break;
            }
            next += node.size();
        }
        if let Mode::Browse(Layout::BySection { expanded }) = &mut self.mode {
            *expanded = target.map_or(Expanded::Nothing, Expanded::Hierarchy);
        }
    }

    pub(super) fn explanation(&self, section: usize, item: &ContextItem) -> String {
        let kind = self.sections()[section].kind;
        let why = match kind {
            SectionKind::SystemPrompt => "Sets the agent's instructions and operating context.",
            SectionKind::Tools | SectionKind::McpTools => {
                "Describes an available tool and its input schema to the model."
            }
            SectionKind::CompactionSummary => {
                "Carries condensed earlier conversation into the request."
            }
            SectionKind::Memory if item.position.is_none() => {
                "Reference only: previous-turn recall, not in this request or its total. Next-turn recall is not yet known."
            }
            SectionKind::Memory => "Supplies recalled information selected for this sent request.",
            SectionKind::Messages => "Carries conversation content into the request.",
        };
        format!(
            "What: {}\nWhy: {why}\nTokens: ~{} (section estimate, not provider usage).\n\nOriginal body / schema\n{}",
            item.label,
            format_token_count(item.tokens),
            if item.text.is_empty() {
                "Content unavailable: the report contains no body or schema for this item."
            } else {
                &item.text
            }
        )
    }
}

pub(super) fn excluded_document(index: usize, item: &ExcludedItem) -> Document {
    let mut document = excluded::document(index, item);
    document.text = format!(
        concat!(
            "What: excluded session history — {}\nWhy: {}. Compared with the projected next request, ",
            "not the last sent request.\nTokens: ~{} (reference estimate; outside request total).\n\nOriginal text\n{}"
        ),
        item.label,
        excluded::reason_text(item.reason),
        format_token_count(item.tokens),
        document.text
    );
    document
}

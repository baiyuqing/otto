//! TUI state and composition. Terminal input is translated to semantic intents
//! by `input`; this module owns the feature stack and transcript.
use super::commands::Completion as Suggestion;
use super::{
    attach::Remote,
    backend::{self, Completion, Driver, Reply, Request, Ticket},
    entries::{self, Entry, EntryKind},
    features::{self, Presenter, Run, Transition},
    interaction::{self, Activation, View},
    selection::Selection,
    widgets::Geometry,
};
use crossterm::event::{KeyCode, KeyEvent};
use interaction::composer::{Composer, Edit};
use otto_controller::{Controller, Info};
use otto_core::{
    model::{Message, Usage},
    tool::ToolResult,
};
use otto_events::{APPROVAL_DECIDED, APPROVAL_REQUESTED, USER_MESSAGE, WireEvent};
use otto_subagent::tasks::Task;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    future,
    ops::{Deref, DerefMut},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

mod completion;
mod events;
mod image_draft;
mod keys;
mod lifecycle;
mod observer;
mod pinned_input;
mod prompt_batch;
pub(crate) use pinned_input::{InputPhase, PinnedRow, SendOutcome};
mod queued_input;
mod requests;
mod submission;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnStatus {
    pub phase: String,
    pub turn_elapsed: Duration,
}
const COMPOSER_NOTICE_LIFETIME: Duration = Duration::from_secs(5);
const CTRL_C_ARM_WINDOW: Duration = Duration::from_secs(1);
const CTRL_C_EXIT_STATUS: &str = "press Ctrl+C again to exit";

#[derive(Clone, Copy)]
pub(crate) enum Backend<'a> {
    Local(&'a Controller),
    Attach(&'a Remote),
}
impl Backend<'_> {
    pub(crate) fn info(&self) -> Info {
        match self {
            Self::Local(c) => c.info(),
            Self::Attach(r) => r.info(),
        }
    }
    fn history(&self) -> Vec<Message> {
        match self {
            Self::Local(c) => c.history(),
            Self::Attach(r) => r.history(),
        }
    }
}

#[derive(Default)]
pub(crate) enum Screen {
    #[default]
    Chat,
    Observer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Exit,
    Prompt(String),
    /// A prompt dispatched from the queued input; its delivery is
    /// [`otto_core::model::InputDelivery::Queued`].
    QueuedPrompt(String),
    ImagePrompt,
    LocalPrompt {
        text: String,
        input_id: String,
        delivery: otto_core::model::InputDelivery,
    },
    Compact(String),
    Login(String),
    McpLogin(String),
    CancelTurn,
}

struct ComposerNotice {
    heading: &'static str,
    lines: Vec<String>,
    deadline: tokio::time::Instant,
}

pub(crate) struct App {
    pub entries: Vec<Entry>,
    pub usage: Usage,
    /// Whether every accumulated usage report included a cache breakdown.
    pub cache_breakdown_complete: Option<bool>,
    pub info: Info,
    pub composer: Composer,
    prompt_batch: Option<prompt_batch::PromptBatch>,
    pub(super) draft_images: Vec<otto_core::model::Block>,
    pub(super) queued_input: queued_input::QueuedInput,
    pub(super) pinned_inputs: pinned_input::PinnedInputs,
    /// Admission completions are correlated by ticket, never by message text.
    local_admissions: HashMap<(u64, u64), String>,
    pub(super) noticed_unresolved_inputs: std::collections::HashSet<(String, String, String)>,
    /// The latest successful model or reasoning selection, kept as one
    /// single-line item per banner row instead of appended to the transcript.
    composer_notice: Option<ComposerNotice>,
    /// The newest guidance the active run has queued, painted only from a
    /// back-end read: the TUI never guesses what the run accepted.
    pub queued_steer: Option<otto_agent::steering::Message>,
    /// Every queued guidance item, in admission order; transient display only.
    pub pending_steers: Vec<otto_agent::steering::Message>,
    steering_generation: Option<u64>,
    /// IDs already represented by a delivery notification in this lifecycle.
    delivered_steers: HashSet<u64>,
    pub new_messages: bool,
    /// Set when a turn ends. The next `redraw` writes every cell instead of
    /// only the changed ones, so terminal cells that differ from ratatui's
    /// previous buffer are overwritten.
    pub(crate) full_repaint: bool,
    /// Guidance Ctrl+U asked the runtime to withdraw. Its text returns to an
    /// empty composer only after the runtime reports it as withdrawn.
    recalling_steer: Option<otto_agent::steering::Message>,
    awaiting_user_echo: Option<String>,
    optimistic_user_echo: Option<String>,
    pub scroll: Option<u16>,
    pub max_scroll: u16,
    pub unread_banner: ratatui::layout::Rect,
    pub unread_press: Option<(u16, u16)>,
    /// Rendered transcript rows kept between frames; synced by the renderer.
    pub transcript_cache: super::transcript::render_cache::RenderCache,
    pub selection: Option<Selection>,
    pub transcript_selection: super::transcript_selection::TranscriptSelection,
    pub show_details: bool,
    /// Pressed hint cell; cleared on drag or unrelated input.
    pub hint_press: Option<(u16, u16)>,
    pub link_press: Option<(u16, u16, String)>,
    pub tasks: Vec<Task>,
    pub(crate) screen: Screen,
    pub observer: super::observer::Observer,
    observer_refreshed: Option<Instant>,
    pub(crate) attached: bool,
    pub driver: Option<Driver>,
    pub geometry: Geometry,
    pub surfaces: interaction::Host<Box<dyn Presenter>>,
    pub connected: bool,
    catalog: features::Catalog,
    generations: HashMap<u64, u64>,
    pending: HashSet<(u64, u64)>,
    writes: HashSet<(u64, u64)>,
    session_changes: HashSet<(u64, u64)>,
    /// Request tickets whose successful receipts belong above the composer.
    composer_feedback: HashSet<(u64, u64)>,
    requests: Vec<(Ticket, Request)>,
    actions: VecDeque<Action>,
    busy_since: Option<Instant>,
    phase: (String, Instant),
    model_since: Option<Instant>,
    pub(crate) last_llm: Option<Duration>,
    retry_event: Option<WireEvent>,
    pub status: Option<String>,
    ctrl_c_armed_at: Option<Instant>,
    skill_names: Vec<String>,
    hidden_approvals: HashSet<String>,
    /// The last approval snapshot, kept for a surface that defers approvals.
    approval_snapshot: Vec<otto_core::approval::Request>,
    /// Approvals that arrived as events while a surface deferred them.
    deferred_approvals: Vec<features::Approval>,
    pub(super) program_status: super::program_status::Status,
    /// OSC 7577 resume command; disabled unless the entry point enables it.
    pub(super) program_resume: crate::program_resume::ProgramResume,
}
impl Deref for App {
    type Target = Composer;
    fn deref(&self) -> &Composer {
        &self.composer
    }
}
impl DerefMut for App {
    fn deref_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }
}

fn skill_state_completions(name: &str, prefix: &str) -> Vec<Suggestion> {
    ["enabled", "disabled"]
        .into_iter()
        .filter(|state| state.starts_with(prefix))
        .map(|state| Suggestion {
            replacement: format!("/skill set {name} {state}"),
            description: "set skill state".to_string(),
        })
        .collect()
}

impl App {
    pub(super) fn show_composer_notice(&mut self, message: &str) {
        self.set_composer_notice("◆ UPDATED  ", message);
    }

    fn set_composer_notice(&mut self, heading: &'static str, message: &str) {
        self.composer_notice = Some(ComposerNotice {
            heading,
            lines: message.lines().map(str::to_owned).collect(),
            deadline: tokio::time::Instant::now() + COMPOSER_NOTICE_LIFETIME,
        });
    }

    /// Route only the canonical admission rejection away from the transcript.
    pub(super) fn show_prompt_busy(&mut self, message: &str) -> bool {
        if message != otto_controller::PROMPT_ACTIVE {
            return false;
        }
        self.set_composer_notice("◆ BUSY  ", message);
        true
    }

    pub(super) fn report_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        if !self.show_prompt_busy(&message) {
            self.push_system(message);
        }
    }

    pub(super) fn composer_notice_lines(&self) -> &[String] {
        self.composer_notice
            .as_ref()
            .map_or(&[], |notice| &notice.lines)
    }

    pub(super) fn composer_notice_heading(&self) -> &'static str {
        self.composer_notice
            .as_ref()
            .map_or("", |notice| notice.heading)
    }

    pub(super) fn expire_composer_notice(&mut self) -> bool {
        if self
            .composer_notice
            .as_ref()
            .is_some_and(|notice| tokio::time::Instant::now() >= notice.deadline)
        {
            self.composer_notice = None;
            return true;
        }
        false
    }

    pub fn new(backend: &Backend<'_>) -> Self {
        Self::with_catalog(backend, features::Catalog::default())
    }
    pub(crate) fn with_catalog(backend: &Backend<'_>, catalog: features::Catalog) -> Self {
        let (mut entries, usage) = entries::entries_from_history(&backend.history());
        entries::project_local_commands(&mut entries, &backend.info().local_commands);
        let composer = Composer::new(prompt_history(&entries));
        let cache_breakdown_complete =
            (usage.input_tokens != 0 || usage.output_tokens != 0).then_some(false);
        let mut app = Self {
            entries,
            usage,
            cache_breakdown_complete,
            info: backend.info(),
            composer,
            prompt_batch: None,
            draft_images: Vec::new(),
            queued_input: Default::default(),
            pinned_inputs: Default::default(),
            local_admissions: HashMap::new(),
            noticed_unresolved_inputs: Default::default(),
            composer_notice: None,
            queued_steer: None,
            pending_steers: Vec::new(),
            steering_generation: None,
            delivered_steers: HashSet::new(),
            new_messages: false,
            recalling_steer: None,
            awaiting_user_echo: None,
            optimistic_user_echo: None,
            scroll: None,
            max_scroll: Default::default(),
            unread_banner: Default::default(),
            unread_press: None,
            transcript_cache: Default::default(),
            selection: None,
            transcript_selection: Default::default(),
            show_details: false,
            hint_press: None,
            link_press: None,
            tasks: Vec::new(),
            screen: Screen::Chat,
            observer: Default::default(),
            observer_refreshed: None,
            attached: matches!(backend, Backend::Attach(_)),
            driver: None,
            geometry: Default::default(),
            surfaces: Default::default(),
            connected: true,
            catalog,
            generations: HashMap::new(),
            pending: HashSet::new(),
            writes: HashSet::new(),
            session_changes: HashSet::new(),
            composer_feedback: HashSet::new(),
            requests: Vec::new(),
            actions: VecDeque::new(),
            busy_since: None,
            phase: ("".into(), Instant::now()),
            model_since: None,
            last_llm: None,
            retry_event: None,
            status: None,
            ctrl_c_armed_at: None,
            skill_names: Vec::new(),
            hidden_approvals: HashSet::new(),
            approval_snapshot: Vec::new(),
            deferred_approvals: Vec::new(),
            program_status: super::program_status::Status::default(),
            full_repaint: false,
            program_resume: Default::default(),
        };
        app.refresh_tasks(backend);
        app
    }
}

fn append_stream(entries: &mut Vec<Entry>, id: &str, kind: EntryKind, text: &str) {
    // Status notices may arrive between chunks of the same provider reply.
    // Only content rows or an explicitly closed stream delimit its output.
    if let Some(last) = entries
        .iter_mut()
        .rev()
        .find(|entry| entry.kind != Some(EntryKind::System))
        .filter(|e| e.kind == Some(kind) && e.id == id)
    {
        last.raw.push_str(text)
    } else {
        entries.push(Entry {
            id: id.into(),
            kind: Some(kind),
            raw: text.into(),
            ..Entry::default()
        })
    }
}
/// Close live rows without dropping their contents or informational notices.
fn close_streams(entries: &mut [Entry]) {
    for (index, entry) in entries.iter_mut().enumerate().rev() {
        if matches!(entry.id.as_str(), "streaming" | "streaming-reasoning") {
            entry.id = format!("completed-stream-{index}");
        } else if entry.kind != Some(EntryKind::System) {
            break;
        }
    }
}

/// The prompts a session already had, oldest first, for the composer's recall.
fn prompt_history(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.kind == Some(EntryKind::User))
        .map(|e| e.raw.clone())
        .collect()
}
struct OperationReceipt {
    message: String,
    info: Info,
    history: Option<Vec<Message>>,
    prompt: Option<String>,
    /// Text placed in the editor, not sent.
    draft: Option<String>,
}
fn operation_receipt(reply: &Reply) -> Option<OperationReceipt> {
    match reply {
        Reply::Operation {
            message,
            info,
            history,
            prompt,
        } => Some(OperationReceipt {
            message: message.clone(),
            info: info.clone(),
            history: history.clone(),
            prompt: prompt.clone(),
            draft: None,
        }),
        Reply::Forked {
            message,
            info,
            history,
            draft,
        } => Some(OperationReceipt {
            message: message.clone(),
            info: info.clone(),
            history: Some(history.clone()),
            prompt: None,
            draft: draft.clone(),
        }),
        _ => None,
    }
}
pub(crate) fn compaction_line(result: &otto_events::WireCompaction) -> String {
    if result.noop {
        return "[context] no-op".into();
    }
    match (result.tokens_before, result.estimated_tokens_after) {
        (Some(before), Some(after)) => format!(
            "[context] compacted {} → {} tokens",
            super::layout::format_token_count(before),
            super::layout::format_token_count(after)
        ),
        (Some(before), None) => format!(
            "[context] compacted {} tokens",
            super::layout::format_token_count(before)
        ),
        (None, _) => "[context] compacted".into(),
    }
}

#[cfg(test)]
mod tests;

use crate::host_summary::HostSummary;
use crate::operation_types::OperationId;
use crate::prop_browser::PropertyHistoryRecord;
use crate::resource_browser::EventBrowserPayload;
use crate::resource_browser::HistoryRecord as ResourceHistoryRecord;
use crate::resource_type::ResourceType;
use crate::tags::TagsView;
use crate::vm_power_actions::VmActionContext;
use crate::vm_summary::VmSummary;
use anyhow::{Context, Result};
use futures::{FutureExt, StreamExt};
use ratatui::crossterm::event::Event as CrosstermEvent;
use std::collections::VecDeque;
use tokio::sync::mpsc;
use vim_rs::core::client::Error as ClientError;
use vim_rs::core::error::Error;
use vim_rs::core::hub::HubStatus;
use vim_rs::types::structs::ManagedObjectReference;

/// Representation of all possible events.
#[derive(Debug)]
pub enum Event {
    /// Crossterm events.
    ///
    /// These events are emitted by the terminal.
    Crossterm(CrosstermEvent),
    /// Application events.
    ///
    /// Events that are specific to the application.
    App(Box<AppEvent>),
}

/// Application events.
#[derive(Debug)]
pub enum AppEvent {
    /// Quit the application.
    Quit,
    /// The server knows now what the view wants. The objects follow through its mailbox.
    ViewOpened {
        view: u64,
    },
    /// A view could not be opened on the server.
    ViewFailed {
        view: u64,
        error: Error,
    },
    /// The update hub with this number has another state.
    HubStatus {
        hub: u64,
        status: HubStatus,
    },
    /// The answer to Ctrl-R, asked while the hub with this number was in use.
    ServerChecked {
        hub: u64,
        result: Result<(), ClientError>,
    },
    /// The new login that the hub with this number needed is done.
    LoggedIn {
        hub: u64,
        result: Result<(), String>,
    },

    /// Search events.
    OpenSearch,
    SearchCompleted(String),

    /// Resource selection events.
    ResourceSelected(ResourceType),
    OpenResourceSelection,

    /// Load object properties.
    LoadProperties(ManagedObjectReference),

    /// Open a static JSON tree for an event (data object, not a managed object).
    LoadEventProperties(Box<EventBrowserPayload>),

    /// Open VM power-actions flow for the given VM (prefetch path + disabled methods in `App`).
    OpenVmActions(ManagedObjectReference),

    /// Open VM summary popup (async fetch via ops).
    OpenVmSummary(ManagedObjectReference),

    ResourceManagerHistory(ResourceHistoryRecord),
    PropertyManagerHistory(PropertyHistoryRecord),

    /// Background perf worker completed a table poll cycle for `generation`.
    PerfResult {
        generation: u64,
    },

    /// Open the performance overview for one host or virtual machine.
    OpenPerfOverview {
        moref: ManagedObjectReference,
        name: String,
    },

    /// Background perf worker finished an overview poll for `generation`.
    PerfOverviewResult {
        generation: u64,
    },

    // --- Async ops facility (see `crate::ops`) ---
    /// VM action prefetch finished successfully (`request_id` matches UI submission).
    VmActionPrefetchSucceeded {
        request_id: OperationId,
        context: VmActionContext,
    },
    /// VM action prefetch failed (`request_id` matches UI submission).
    VmActionPrefetchFailed {
        request_id: OperationId,
        error: String,
    },
    /// VM summary fetch succeeded (`request_id` matches UI submission).
    VmSummarySucceeded {
        request_id: OperationId,
        summary: VmSummary,
    },
    /// VM summary fetch failed (`request_id` matches UI submission).
    VmSummaryFailed {
        request_id: OperationId,
        error: String,
    },
    /// Open host summary popup (async fetch via ops).
    OpenHostSummary(ManagedObjectReference),
    /// Host summary fetch succeeded (`request_id` matches UI submission).
    HostSummarySucceeded {
        request_id: OperationId,
        summary: HostSummary,
    },
    /// Host summary fetch failed (`request_id` matches UI submission).
    HostSummaryFailed {
        request_id: OperationId,
        error: String,
    },
    /// The tags for a VM or host summary arrived, or can't be loaded.
    TagsLoaded {
        request_id: OperationId,
        tags: TagsView,
    },
    /// A queued inventory operation completed successfully.
    OperationSucceeded {
        op_id: OperationId,
        message: String,
    },
    /// A queued inventory operation failed.
    OperationFailed {
        op_id: OperationId,
        error: String,
    },
}

/// Terminal event handler.
#[derive(Debug)]
pub struct EventHandler {
    /// Event sender channel.
    sender: mpsc::UnboundedSender<Event>,
    /// Event receiver channel.
    receiver: mpsc::UnboundedReceiver<Event>,
    /// What the UI has sent to itself while it handled an event. This goes before everything in
    /// the channel: a key that opens a pop-up must open it before the next key is handled.
    own: VecDeque<AppEvent>,

    event_dispatch: Option<tokio::task::JoinHandle<Result<()>>>,
}

impl EventHandler {
    /// Constructs a new instance of [`EventHandler`] and spawns a task for terminal input.
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        let internal_sender = sender.clone();
        let event_dispatch = tokio::spawn(run_terminal_loop(internal_sender));
        Self {
            sender,
            receiver,
            own: VecDeque::new(),
            event_dispatch: Some(event_dispatch),
        }
    }

    /// Clone the channel used to enqueue [`Event`]s (e.g. for background workers).
    pub fn clone_event_sender(&self) -> mpsc::UnboundedSender<Event> {
        self.sender.clone()
    }

    /// Receives the next event: first the app events of [`Self::send`], then the terminal and the
    /// background tasks.
    ///
    /// This function blocks until an event is received.
    ///
    /// # Errors
    ///
    /// This function returns an error if the sender channel is disconnected. This can happen if an
    /// error occurs in the event thread. In practice, this should not happen unless there is a
    /// problem with the underlying terminal.
    pub async fn next(&mut self) -> Result<Event> {
        if let Some(event) = self.own.pop_front() {
            return Ok(Event::App(Box::new(event)));
        }
        self.receiver
            .recv()
            .await
            .context("Failed to receive event")
    }

    /// Queue an app event from the UI itself. It is handled before any key that is typed already.
    ///
    /// Background tasks use [`Self::clone_event_sender`] instead.
    pub fn send(&mut self, app_event: AppEvent) {
        self.own.push_back(app_event);
    }

    /// Closes the receiver and waits for the terminal task to finish.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.receiver.close();
        if let Some(event_dispatch) = self.event_dispatch.take() {
            event_dispatch.await??;
        }
        Ok(())
    }
}

/// Reads the terminal until the receiver is closed.
async fn run_terminal_loop(sender: mpsc::UnboundedSender<Event>) -> Result<()> {
    let mut reader = crossterm::event::EventStream::new();
    loop {
        tokio::select! {
            _ = sender.closed() => {
                break;
            }
            Some(Ok(evt)) = reader.next().fuse() => {
                let _ = sender.send(Event::Crossterm(evt));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent};

    fn without_terminal() -> EventHandler {
        let (sender, receiver) = mpsc::unbounded_channel();
        EventHandler {
            sender,
            receiver,
            own: VecDeque::new(),
            event_dispatch: None,
        }
    }

    #[tokio::test]
    async fn own_events_go_before_typed_keys() {
        let mut events = without_terminal();
        let terminal = events.clone_event_sender();
        for c in ['/', 'q'] {
            let key = KeyEvent::from(KeyCode::Char(c));
            terminal
                .send(Event::Crossterm(CrosstermEvent::Key(key)))
                .unwrap();
        }
        let is_key = |event: Event, c| matches!(event, Event::Crossterm(CrosstermEvent::Key(key)) if key.code == KeyCode::Char(c));
        let is_app = |event: Event| match event {
            Event::App(event) => *event,
            Event::Crossterm(event) => panic!("{event:?} came too early"),
        };

        assert!(is_key(events.next().await.unwrap(), '/'));
        events.send(AppEvent::OpenSearch);
        events.send(AppEvent::OpenResourceSelection);

        // In the order they were sent, and only then the next key.
        let first = is_app(events.next().await.unwrap());
        assert!(matches!(first, AppEvent::OpenSearch));
        let second = is_app(events.next().await.unwrap());
        assert!(matches!(second, AppEvent::OpenResourceSelection));
        assert!(is_key(events.next().await.unwrap(), 'q'));
    }
}

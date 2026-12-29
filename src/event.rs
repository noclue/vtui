use crate::host_summary::HostSummary;
use crate::operation_types::OperationId;
use crate::prop_browser::PropertyHistoryRecord;
use crate::resource_browser::EventBrowserPayload;
use crate::resource_browser::HistoryRecord as ResourceHistoryRecord;
use crate::resource_type::ResourceType;
use crate::vm_power_actions::VmActionContext;
use crate::vm_summary::VmSummary;
use anyhow::{Context, Result};
use futures::{FutureExt, StreamExt};
use ratatui::crossterm::event::Event as CrosstermEvent;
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
            event_dispatch: Some(event_dispatch),
        }
    }

    /// Clone the channel used to enqueue [`Event`]s (e.g. for background workers).
    pub fn clone_event_sender(&self) -> mpsc::UnboundedSender<Event> {
        self.sender.clone()
    }

    /// Receives an event from the sender.
    ///
    /// This function blocks until an event is received.
    ///
    /// # Errors
    ///
    /// This function returns an error if the sender channel is disconnected. This can happen if an
    /// error occurs in the event thread. In practice, this should not happen unless there is a
    /// problem with the underlying terminal.
    pub async fn next(&mut self) -> Result<Event> {
        self.receiver
            .recv()
            .await
            .context("Failed to receive event")
    }

    /// Queue an app event to be sent to the event receiver.
    ///
    /// This is useful for sending events to the event handler which will be processed by the next
    /// iteration of the application's event loop.
    pub fn send(&mut self, app_event: AppEvent) {
        // Ignore the result as the reciever cannot be dropped while this struct still has a
        // reference to it
        let _ = self.sender.send(Event::App(Box::new(app_event)));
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

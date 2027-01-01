use crate::body_pane::{BodyPane, PaneAction};
use crate::event::{AppEvent, Event, EventHandler};
use crate::hints;
use crate::history::{History, HistoryManager};
use crate::host_summary_ui::{HostSummaryKeyOutcome, HostSummaryUi};
use crate::live::{LiveSource, start_hub};
use crate::login::Login;
use crate::operation_types::OperationId;
use crate::ops::types::{InventoryOperation, OperationRequest};
use crate::ops::{OpsHandle, spawn_ops_supervisor};
use crate::perf_overview::{PerfOverview, kind_label, new_overview_store};
use crate::perf_worker::{PerfRequest, run_perf_worker};
use crate::polling_policy;
use crate::prop_browser::{
    BrowserMetadata, PropertyBrowserManager, PropertyHistoryRecord, StaticPropertyBrowserManager,
};
use crate::resource_browser::event_to_browser_object;
use crate::resource_browser::{HistoryRecord, ResourceManager};
use crate::resource_type::{ResourceSelectionState, ResourceType};
use crate::search::SearchState;
use crate::tags::{TagLoader, TagsView};
use crate::vm_action_ui::{self, VmActionKeyOutcome, VmActionUi};
use crate::vm_power_actions::VmPowerAction;
use crate::vm_summary_ui::{VmSummaryKeyOutcome, VmSummaryUi};
use crossterm::event::{Event as CrosstermEvent, KeyCode, KeyEventKind};
use log::{debug, info, warn};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::{DefaultTerminal, Frame};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use tokio::time::MissedTickBehavior;
use vim_rs::core::client::{Error as ClientError, Transport, VimClientHandle};
use vim_rs::core::error::Error;
use vim_rs::core::hub::HubStatus;
use vim_rs::mo::ServiceInstance;
use vim_rs::types::structs::ManagedObjectReference;

use crate::resource_browser::perf::PerfSnapshotShare;

/// At most one drawing in this time.
const FRAME: Duration = Duration::from_millis(12);
/// The part of a frame for updates from the server.
const APPLY_BUDGET: Duration = Duration::from_millis(4);
/// A hub that ends sooner than this isn't replaced by itself, or that could go on forever.
const MIN_HUB_LIFE: Duration = Duration::from_secs(10);
/// If a new session is lost sooner than this, we don't log in by ourselves. An open request of the
/// hub can take 10 seconds to notice the loss.
const MIN_SESSION_LIFE: Duration = Duration::from_secs(60);
/// For removing the hub's objects at the end. What is left there goes with the session.
const CLOSING_TIME: Duration = Duration::from_secs(2);

/// A view that loads longer than this offers Ctrl-R.
const PATIENCE: Duration = Duration::from_secs(3);
/// For the question whether the server is there, after Ctrl-R.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// How the connection to the server is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Online,
    /// The hub tries again by itself.
    Offline,
    /// The session is lost, and a new login is under way.
    LoggingIn,
    /// Waits for the user.
    Down {
        /// The session is lost too.
        login: bool,
        /// The view of that time. Another view starts a new hub, but never a new login: that could
        /// lock the account.
        view: Option<u64>,
    },
}

impl Link {
    fn label(self) -> Option<&'static str> {
        match self {
            Self::Online => None,
            Self::Offline => Some("offline, retrying. Ctrl-R: now"),
            Self::LoggingIn => Some("logging in again"),
            Self::Down { .. } => Some("disconnected. Ctrl-R: reconnect"),
        }
    }
}

/// Main application object.
pub struct App {
    /// Flag to indicate if the application should quit.
    should_quit: bool,
    /// The update hub, and what else a view needs for live data.
    source: LiveSource,
    /// Counts the hubs. Events of an older one are ignored.
    hub_number: u64,
    hub_started: Instant,
    link: Link,
    /// Ctrl-R was pressed, and the server hasn't answered yet.
    checking: bool,
    /// For a new session when the old one is lost.
    login: Login,
    /// `None` for ESXi, which has no tags.
    tags: Option<TagLoader>,
    /// When the last new login succeeded.
    last_login: Option<Instant>,
    /// The view and the text of the last error from the hub. It can arrive in several ways.
    last_live_error: Option<(Option<u64>, String)>,
    /// Client for interacting with the vSphere API.
    client: VimClientHandle,
    /// Body pane.
    body_pane: BodyPane,
    /// Event dispatcher for processing events.
    events: EventHandler,
    /// Search state for managing the search input and filter.
    search_state: SearchState,
    /// State for managing resource selection.
    resource_selection_state: ResourceSelectionState,
    /// History of previous states for back navigation.
    history: HistoryManager,
    /// VM power action modals (`x` from VM grid).
    vm_action_ui: VmActionUi,
    /// VM summary popup (`s` from VM grid).
    vm_summary_ui: VmSummaryUi,
    /// Host summary popup (`s` from Host grid).
    host_summary_ui: HostSummaryUi,
    /// Outstanding VM power action submitted to [`crate::ops`] (modal already closed).
    vm_action_pending_execute: Option<OperationId>,
    /// Monotonic id generator for ops requests.
    next_operation_id: OperationId,
    /// Submit work to the ops supervisor (sender dropped on quit).
    ops: OpsHandle,
    ops_worker: tokio::task::JoinHandle<()>,
    /// Blocking error popup (e.g. prefetch or action failure).
    error_popup: Option<String>,
    /// Monotonic view id for discarding stale perf worker results.
    perf_generation: u64,
    perf_worker: tokio::task::JoinHandle<()>,
    /// Dropped last so the perf worker observes shutdown after other teardown begins.
    perf_tx: watch::Sender<PerfRequest>,
    /// Last perf demand sent to the worker; used to skip redundant ad-hoc refreshes.
    last_perf_demand: Option<PerfDemandState>,
    /// Session-only. `z` hides the five-row header. `back()` does not change this.
    header_hidden: bool,
}

pub(crate) fn header_constraint_len(hidden: bool) -> u16 {
    if hidden { 0 } else { 5 }
}

pub(crate) fn header_toggle_applies(search_active: bool) -> bool {
    !search_active
}

const ASCII_ART: &str = r#"     ╭───────╮
 ╭─╮╭┴┬─╮ ╭──╯   ▐█▌
 \ \/ / │ │╔═╗╔═╗╭─╮
  \  /  │ │║ ╚╝ ║│ │
   ╰╯   ╰─╯╚════╝╰─╯"#;

#[derive(Clone)]
enum PerfDemandState {
    Paused {
        generation: u64,
    },
    Table {
        generation: u64,
        entities: Vec<ManagedObjectReference>,
        snapshot: PerfSnapshotShare,
    },
    Overview {
        generation: u64,
        entity: ManagedObjectReference,
        store: crate::perf_overview::PerfOverviewShare,
    },
}

impl PerfDemandState {
    fn paused(generation: u64) -> Self {
        Self::Paused { generation }
    }

    fn from_request(req: &PerfRequest) -> Self {
        match req {
            PerfRequest::Table {
                generation,
                entities,
                snapshot,
            } => Self::Table {
                generation: *generation,
                entities: entities.clone(),
                snapshot: snapshot.clone(),
            },
            PerfRequest::Overview {
                generation,
                entity,
                store,
            } => Self::Overview {
                generation: *generation,
                entity: entity.clone(),
                store: store.clone(),
            },
        }
    }

    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Paused {
                    generation: left_generation,
                },
                Self::Paused {
                    generation: right_generation,
                },
            ) => left_generation == right_generation,
            (
                Self::Table {
                    generation: left_generation,
                    entities: left_entities,
                    snapshot: left_snapshot,
                },
                Self::Table {
                    generation: right_generation,
                    entities: right_entities,
                    snapshot: right_snapshot,
                },
            ) => {
                left_generation == right_generation
                    && left_entities == right_entities
                    && Arc::ptr_eq(left_snapshot, right_snapshot)
            }
            (
                Self::Overview {
                    generation: left_generation,
                    entity: left_entity,
                    store: left_store,
                },
                Self::Overview {
                    generation: right_generation,
                    entity: right_entity,
                    store: right_store,
                },
            ) => {
                left_generation == right_generation
                    && left_entity == right_entity
                    && Arc::ptr_eq(left_store, right_store)
            }
            _ => false,
        }
    }
}

impl App {
    /// Sends nothing to the server yet.
    pub fn new(
        events: EventHandler,
        client: VimClientHandle,
        login: Login,
    ) -> anyhow::Result<Self> {
        let (perf_tx, perf_rx) = watch::channel(PerfRequest::initial());
        let event_tx = events.clone_event_sender();
        let client_for_worker = client.clone();
        let perf_worker = tokio::spawn(async move {
            run_perf_worker(client_for_worker, perf_rx, event_tx).await;
        });

        let event_tx_ops = events.clone_event_sender();
        let (ops, ops_worker) = spawn_ops_supervisor(client.clone(), event_tx_ops);

        // Create a new ResourceManager instance
        let hub_number = 1;
        let source = LiveSource {
            hub: start_hub(&client, hub_number, events.clone_event_sender())?,
            client: client.clone(),
            events: events.clone_event_sender(),
            wake: Arc::new(Notify::new()),
        };
        let resource_mgr = ResourceManager::new(source.clone(), ResourceType::VirtualMachine)?;
        let is_vcenter = client.service_content().about.api_type == "VirtualCenter";
        let mut app = Self {
            should_quit: false,
            source,
            hub_number,
            hub_started: Instant::now(),
            link: Link::Online,
            checking: false,
            tags: is_vcenter.then(|| TagLoader::new(login.clone())),
            login,
            last_login: None,
            last_live_error: None,
            client,
            body_pane: BodyPane::ResourceBrowser(Box::new(resource_mgr)),
            events,
            search_state: SearchState::new(),
            resource_selection_state: ResourceSelectionState::new(),
            history: HistoryManager::new(20), // TODO: Make this configurable
            vm_action_ui: VmActionUi::default(),
            vm_summary_ui: VmSummaryUi::default(),
            host_summary_ui: HostSummaryUi::default(),
            vm_action_pending_execute: None,
            next_operation_id: 1,
            ops,
            ops_worker,
            error_popup: None,
            perf_generation: 1,
            perf_worker,
            perf_tx,
            last_perf_demand: None,
            header_hidden: false,
        };
        app.refresh_polling_demand();
        Ok(app)
    }

    /// Recompute the perf worker request from the current UI (body pane + modals).
    fn refresh_polling_demand(&mut self) {
        let mode = polling_policy::perf_poll_mode(
            matches!(self.body_pane, BodyPane::ResourceBrowser(_)),
            self.vm_summary_ui.is_active() || self.host_summary_ui.is_active(),
            matches!(self.body_pane, BodyPane::PerfOverview(_)),
        );
        let next_perf_demand = match mode {
            polling_policy::PerfPollMode::Table => {
                if let BodyPane::ResourceBrowser(ref mut resource_mgr) = self.body_pane {
                    let req = resource_mgr.perf_request(self.perf_generation);
                    self.publish_perf(req)
                } else {
                    self.publish_paused()
                }
            }
            polling_policy::PerfPollMode::Overview => {
                if let BodyPane::PerfOverview(overview) = &self.body_pane {
                    let req = PerfRequest::Overview {
                        entity: overview.moref.clone(),
                        generation: self.perf_generation,
                        store: overview.store.clone(),
                    };
                    self.publish_perf(req)
                } else {
                    self.publish_paused()
                }
            }
            polling_policy::PerfPollMode::Off => self.publish_paused(),
        };
        self.last_perf_demand = Some(next_perf_demand);
    }

    fn publish_perf(&mut self, req: PerfRequest) -> PerfDemandState {
        let next = PerfDemandState::from_request(&req);
        let unchanged = self
            .last_perf_demand
            .as_ref()
            .is_some_and(|prev| prev.matches(&next));
        if !unchanged {
            let _ = self.perf_tx.send_replace(req);
        }
        next
    }

    fn publish_paused(&mut self) -> PerfDemandState {
        let next = PerfDemandState::paused(self.perf_generation);
        let unchanged = self
            .last_perf_demand
            .as_ref()
            .is_some_and(|prev| prev.matches(&next));
        if !unchanged {
            let _ = self
                .perf_tx
                .send_replace(PerfRequest::paused(self.perf_generation));
        }
        next
    }

    fn next_op_id(&mut self) -> OperationId {
        let id = self.next_operation_id;
        self.next_operation_id = self.next_operation_id.saturating_add(1);
        id
    }

    fn submit_op(&mut self, req: OperationRequest) -> Result<(), crate::ops::OpsSubmitError> {
        self.ops.submit(req)
    }

    /// Nothing below this loop may wait for the server. That is why nothing there is `async`.
    pub async fn run(&mut self, mut terminal: DefaultTerminal) -> anyhow::Result<()> {
        let wake = self.source.wake.clone();
        let mut frame = tokio::time::interval(FRAME);
        frame.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // The caption of a view that takes long changes without any event.
        let mut second = tokio::time::interval(Duration::from_secs(1));
        second.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut dirty = true;
        while !self.should_quit {
            tokio::select! {
                // First, or a flood of events could delay the drawing.
                biased;
                _ = frame.tick(), if dirty => {
                    let start = Instant::now();
                    dirty = self.apply_updates(start + APPLY_BUDGET);
                    terminal.draw(|frame| self.draw(frame))?;
                    let time = start.elapsed();
                    if time > FRAME {
                        debug!(target: "frame", "slow frame: {time:?}");
                    }
                }
                event = self.events.next() => {
                    self.handle(event?);
                    dirty = true;
                }
                () = wake.notified(), if !dirty => dirty = true,
                _ = second.tick(), if !dirty && self.is_loading() => dirty = true,
            }
        }
        Ok(())
    }

    /// Closes everything on the server except the session. Call it after the screen is restored:
    /// it can take some seconds.
    pub async fn shutdown(self) {
        let Self {
            source,
            body_pane,
            mut events,
            mut ops,
            ops_worker,
            perf_worker,
            ..
        } = self;
        drop(body_pane);
        ops.shutdown();
        ops_worker.abort();
        perf_worker.abort();
        if let Err(err) = events.shutdown().await {
            warn!("Terminal task failed: {err:#}");
        }
        let closed = tokio::time::timeout(CLOSING_TIME, source.hub.shutdown()).await;
        if closed.is_err() {
            warn!("The update hub didn't finish in time.");
        }
    }

    fn handle(&mut self, event: Event) {
        let result = match event {
            Event::Crossterm(event) => self.handle_terminal_event(&event),
            Event::App(event) => self.handle_app_event(*event),
        };
        if let Err(err) = result {
            warn!("{err:#}");
            self.error_popup = Some(format!("{err:#}"));
        }
        if let Link::Down { login: false, view } = self.link {
            let current = self.view_number();
            if current.is_some() && current != view {
                self.replace_hub();
            }
        }
    }

    /// Takes over what the hub has sent. Returns whether there is more.
    fn apply_updates(&mut self, deadline: Instant) -> bool {
        match self.body_pane.apply(deadline) {
            Ok(applied) => {
                if applied.changed {
                    self.refresh_polling_demand();
                }
                applied.more
            }
            Err(error) => {
                self.refresh_polling_demand();
                self.live_error(&error);
                false
            }
        }
    }

    fn is_loading(&mut self) -> bool {
        self.body_pane
            .live()
            .is_some_and(|live| live.loading_for().is_some())
    }

    /// Ctrl-R. Does nothing while all is well.
    fn reconnect(&mut self) {
        match self.link {
            Link::LoggingIn => {}
            Link::Down { login: true, .. } => self.start_login(),
            Link::Down { login: false, .. } => self.replace_hub(),
            Link::Offline => self.check_server(),
            Link::Online => {
                if self
                    .body_pane
                    .live()
                    .is_some_and(|live| live.label().is_some())
                {
                    self.check_server();
                }
            }
        }
    }

    /// Asks the server for the time. A new hub is started only when it answers: the old one still
    /// has the table that is on the screen.
    fn check_server(&mut self) {
        if std::mem::replace(&mut self.checking, true) {
            return;
        }
        let hub = self.hub_number;
        let client = self.client.with_timeout(CHECK_TIMEOUT);
        let client = client.unwrap_or_else(|| self.client.clone());
        let events = self.events.clone_event_sender();
        tokio::spawn(async move {
            let instance = ServiceInstance::new(client, "ServiceInstance");
            let result = instance.current_time().await.map(drop);
            let event = AppEvent::ServerChecked { hub, result };
            let _ = events.send(Event::App(Box::new(event)));
        });
    }

    fn server_checked(&mut self, result: Result<(), ClientError>) {
        match result {
            Err(error) if error.is_not_authenticated() => self.log_in_again(),
            // The hub goes on trying.
            Err(error) => warn!("The server doesn't answer: {error}"),
            // Unless the hub was faster.
            Ok(()) if self.link == Link::Offline || self.is_loading() => self.replace_hub(),
            Ok(()) => {}
        }
    }

    fn view_number(&mut self) -> Option<u64> {
        self.body_pane.live().map(|live| live.number())
    }

    /// An error of the current view or of the hub. Shown once, however many ways it takes to us.
    fn live_error(&mut self, error: &Error) {
        if error.is_not_authenticated() {
            return self.log_in_again();
        }
        let text = match error.client_error() {
            Some(error) => error.to_string(),
            None => error.to_string(),
        };
        warn!("Live updates failed: {text}");
        let this = Some((self.view_number(), text.clone()));
        if self.last_live_error != this {
            self.last_live_error = this;
            self.error_popup = Some(text);
        }
    }

    fn hub_status_changed(&mut self, status: HubStatus) {
        info!("Update hub: {status:?}");
        let error = match status {
            // The hub can be alive while we log in: it hasn't noticed the lost session yet.
            HubStatus::Working | HubStatus::Retrying { .. }
                if !matches!(self.link, Link::Online | Link::Offline) =>
            {
                return;
            }
            HubStatus::Working => {
                self.link = Link::Online;
                return;
            }
            HubStatus::Retrying { .. } => {
                self.link = Link::Offline;
                return;
            }
            HubStatus::Ended(Err(error)) => error,
            // After our own shutdown.
            _ => return,
        };
        self.live_error(&error);
        if error.is_not_authenticated() {
            return;
        }
        if self.hub_started.elapsed() >= MIN_HUB_LIFE {
            self.replace_hub();
            return;
        }
        // Probably the server's answer for this view can't be read.
        if matches!(self.body_pane, BodyPane::PropertyBrowser(_)) && !self.history.is_empty() {
            self.start_hub();
            if let Err(err) = self.back() {
                warn!("Going back failed: {err:#}");
            }
            return;
        }
        self.link = Link::Down {
            login: false,
            view: self.view_number(),
        };
    }

    /// Starts a login in the background, unless the last one failed or didn't help: then only
    /// Ctrl-R does, because many logins could lock the account.
    fn log_in_again(&mut self) {
        if matches!(self.link, Link::LoggingIn | Link::Down { login: true, .. }) {
            return;
        }
        if self
            .last_login
            .is_some_and(|login| login.elapsed() < MIN_SESSION_LIFE)
        {
            warn!("The new session is lost already.");
            self.link = Link::Down {
                login: true,
                view: self.view_number(),
            };
            return;
        }
        self.start_login();
    }

    fn start_login(&mut self) {
        info!("The session is lost. Logging in again.");
        self.link = Link::LoggingIn;
        let login = self.login.clone();
        let hub = self.hub_number;
        let events = self.events.clone_event_sender();
        tokio::spawn(async move {
            let result = login.run().await;
            let event = AppEvent::LoggedIn { hub, result };
            let _ = events.send(Event::App(Box::new(event)));
        });
    }

    /// Dropping the old hub ends it.
    fn start_hub(&mut self) {
        let number = self.hub_number + 1;
        match start_hub(&self.client, number, self.events.clone_event_sender()) {
            Ok(hub) => {
                self.source.hub = hub;
                self.hub_number = number;
                self.hub_started = Instant::now();
                self.link = Link::Online;
                self.last_live_error = None;
            }
            Err(error) => {
                self.link = Link::Down {
                    login: false,
                    view: self.view_number(),
                };
                self.live_error(&error);
            }
        }
    }

    /// Starts a new hub, and opens the current view again at the same position.
    fn replace_hub(&mut self) {
        self.start_hub();
        if matches!(self.link, Link::Down { .. }) {
            return;
        }
        let source = self.source.clone();
        let opened = match &mut self.body_pane {
            BodyPane::ResourceBrowser(resource_mgr) => {
                let record = HistoryRecord::from_current_state(resource_mgr);
                ResourceManager::from_history_record(record, source)
                    .map(|mgr| BodyPane::ResourceBrowser(Box::new(mgr)))
            }
            BodyPane::PropertyBrowser(prop_mgr) => {
                let (obj, state) = prop_mgr.take_position();
                PropertyBrowserManager::new(source, obj, Some(state)).map(BodyPane::PropertyBrowser)
            }
            BodyPane::StaticPropertyBrowser(_) | BodyPane::PerfOverview(_) => return,
        };
        match opened {
            Ok(body_pane) => {
                self.perf_generation = self.perf_generation.saturating_add(1);
                self.body_pane = body_pane;
                self.refresh_polling_demand();
            }
            Err(err) => self.error_popup = Some(format!("{err:#}")),
        }
    }

    fn handle_app_event(&mut self, event: AppEvent) -> anyhow::Result<()> {
        match event {
            AppEvent::ViewOpened { view } => {
                if let Some(live) = self.body_pane.live().filter(|live| live.number() == view) {
                    live.set_opened();
                }
            }
            AppEvent::ViewFailed { view, error } => {
                if let Some(live) = self.body_pane.live().filter(|live| live.number() == view) {
                    live.fail();
                    self.live_error(&error);
                }
            }
            AppEvent::HubStatus { hub, status } => {
                if hub == self.hub_number {
                    self.hub_status_changed(status);
                }
            }
            AppEvent::ServerChecked { hub, result } => {
                self.checking = false;
                if hub == self.hub_number && matches!(self.link, Link::Online | Link::Offline) {
                    self.server_checked(result);
                }
            }
            AppEvent::LoggedIn { hub, result } => {
                if hub == self.hub_number {
                    match result {
                        Ok(()) => {
                            self.last_login = Some(Instant::now());
                            self.replace_hub();
                        }
                        Err(error) => {
                            warn!("The new login failed: {error}");
                            self.link = Link::Down {
                                login: true,
                                view: self.view_number(),
                            };
                            self.error_popup = Some(format!("Login failed: {error}"));
                        }
                    }
                }
            }
            AppEvent::Quit => {
                info!("Quitting...");
                self.should_quit = true;
            }
            AppEvent::OpenSearch => self.search_state.activate(),
            AppEvent::SearchCompleted(filter) => {
                debug!("SearchCompleted. filter: {:?}", filter);
                if let BodyPane::ResourceBrowser(ref mut resource_mgr) = self.body_pane {
                    resource_mgr.set_filter(Some(filter));
                }
                self.refresh_polling_demand();
            }
            AppEvent::OpenResourceSelection => self.resource_selection_state.activate(),
            AppEvent::ResourceSelected(resource_type) => {
                info!("Resource Type Selected. resource_type: {:?}", resource_type);
                match &mut self.body_pane {
                    BodyPane::ResourceBrowser(resource_mgr) => {
                        resource_mgr.load_resource_type(resource_type, &mut self.events)?;
                        self.perf_generation = self.perf_generation.saturating_add(1);
                    }
                    BodyPane::PropertyBrowser(prop_mgr) => {
                        prop_mgr.save_state(&mut self.events);
                        self.replace_with_resource_browser(resource_type)?;
                    }
                    BodyPane::StaticPropertyBrowser(static_mgr) => {
                        static_mgr.save_state(&mut self.events);
                        self.replace_with_resource_browser(resource_type)?;
                    }
                    BodyPane::PerfOverview(_) => {
                        self.replace_with_resource_browser(resource_type)?;
                    }
                }
                self.refresh_polling_demand();
            }
            AppEvent::OpenVmActions(vm_ref) => {
                let request_id = self.next_op_id();
                self.vm_action_ui.start_prefetch_loading(request_id);
                let req = OperationRequest::PrefetchVmActions {
                    request_id,
                    vm: vm_ref,
                };
                if self.submit_op(req).is_err() {
                    self.vm_action_ui.close();
                    self.error_popup =
                        Some("Could not queue VM action prefetch (ops worker unavailable).".into());
                }
            }
            AppEvent::VmActionPrefetchSucceeded {
                request_id,
                context,
            } => {
                if self.vm_action_ui.prefetch_is_pending(request_id) {
                    let actions = VmPowerAction::visible(&context.disabled_method);
                    self.vm_action_ui.open_menu(context, actions);
                }
            }
            AppEvent::VmActionPrefetchFailed { request_id, error } => {
                if self.vm_action_ui.prefetch_is_pending(request_id) {
                    self.vm_action_ui.close();
                    self.error_popup = Some(error);
                }
            }
            AppEvent::OpenVmSummary(vm_ref) => {
                self.host_summary_ui.close();
                let request_id = self.next_op_id();
                let vm_label = format!("{}:{}", vm_ref.r#type.as_str(), vm_ref.value);
                info!(
                    target: "vm_summary",
                    "vm summary: open (queue fetch) request_id={request_id} vm={vm_label}"
                );
                self.vm_summary_ui.start_loading(request_id);
                if let Some(tags) = &self.tags {
                    self.vm_summary_ui.set_tags(request_id, TagsView::Loading);
                    tags.load(request_id, &vm_ref, self.events.clone_event_sender());
                }
                let req = OperationRequest::PrefetchVmSummary {
                    request_id,
                    vm: vm_ref,
                };
                if self.submit_op(req).is_err() {
                    warn!(
                        target: "vm_summary",
                        "vm summary: could not queue fetch request_id={request_id} vm={vm_label} (ops worker unavailable)"
                    );
                    self.vm_summary_ui.close();
                    self.error_popup =
                        Some("Could not queue VM summary fetch (ops worker unavailable).".into());
                }
                self.refresh_polling_demand();
            }
            AppEvent::OpenHostSummary(host_ref) => {
                self.vm_summary_ui.close();
                let request_id = self.next_op_id();
                let host_label = format!("{}:{}", host_ref.r#type.as_str(), host_ref.value);
                info!(
                    target: "host_summary",
                    "host summary: open (queue fetch) request_id={request_id} host={host_label}"
                );
                self.host_summary_ui.start_loading(request_id);
                if let Some(tags) = &self.tags {
                    self.host_summary_ui.set_tags(request_id, TagsView::Loading);
                    tags.load(request_id, &host_ref, self.events.clone_event_sender());
                }
                let req = OperationRequest::PrefetchHostSummary {
                    request_id,
                    host: host_ref,
                };
                if self.submit_op(req).is_err() {
                    warn!(
                        target: "host_summary",
                        "host summary: could not queue fetch request_id={request_id} host={host_label} (ops worker unavailable)"
                    );
                    self.host_summary_ui.close();
                    self.error_popup =
                        Some("Could not queue host summary fetch (ops worker unavailable).".into());
                }
                self.refresh_polling_demand();
            }
            AppEvent::VmSummarySucceeded {
                request_id,
                summary,
            } => {
                if self.vm_summary_ui.pending_matches(request_id) {
                    self.vm_summary_ui.apply_success(request_id, summary);
                } else {
                    debug!(
                        target: "vm_summary",
                        "vm summary: ignoring VmSummarySucceeded (stale request_id={} name={})",
                        request_id,
                        summary.vm_name
                    );
                }
            }
            AppEvent::VmSummaryFailed { request_id, error } => {
                if self.vm_summary_ui.pending_matches(request_id) {
                    self.vm_summary_ui.close();
                    self.error_popup = Some(error);
                    self.refresh_polling_demand();
                } else {
                    debug!(
                        target: "vm_summary",
                        "vm summary: ignoring VmSummaryFailed (stale request_id={request_id}): {error}"
                    );
                }
            }
            AppEvent::HostSummarySucceeded {
                request_id,
                summary,
            } => {
                if self.host_summary_ui.pending_matches(request_id) {
                    self.host_summary_ui.apply_success(request_id, summary);
                } else {
                    debug!(
                        target: "host_summary",
                        "host summary: ignoring HostSummarySucceeded (stale request_id={} name={})",
                        request_id,
                        summary.host_name
                    );
                }
            }
            AppEvent::HostSummaryFailed { request_id, error } => {
                if self.host_summary_ui.pending_matches(request_id) {
                    self.host_summary_ui.close();
                    self.error_popup = Some(error);
                    self.refresh_polling_demand();
                } else {
                    debug!(
                        target: "host_summary",
                        "host summary: ignoring HostSummaryFailed (stale request_id={request_id}): {error}"
                    );
                }
            }
            // Each ignores what isn't for the summary that it shows.
            AppEvent::TagsLoaded { request_id, tags } => {
                self.vm_summary_ui.set_tags(request_id, tags.clone());
                self.host_summary_ui.set_tags(request_id, tags);
            }
            AppEvent::OperationSucceeded { op_id, message } => {
                if self.vm_action_pending_execute == Some(op_id) {
                    self.vm_action_pending_execute = None;
                    debug!("VM op succeeded: {}", message);
                }
            }
            AppEvent::OperationFailed { op_id, error } => {
                if self.vm_action_pending_execute == Some(op_id) {
                    self.vm_action_pending_execute = None;
                    self.error_popup = Some(error);
                }
            }
            AppEvent::LoadProperties(moref) => {
                info!("LoadProperties. moref: {:?}", moref);
                self.body_pane = BodyPane::PropertyBrowser(PropertyBrowserManager::new(
                    self.source.clone(),
                    moref,
                    None,
                )?);
                self.refresh_polling_demand();
            }
            AppEvent::LoadEventProperties(payload) => {
                let payload = *payload;
                info!("LoadEventProperties. title: {}", payload.title);
                let metadata = BrowserMetadata {
                    title: payload.title,
                    dump_prefix: payload.dump_prefix,
                };
                let root = event_to_browser_object(&payload.event)?;
                self.body_pane = BodyPane::StaticPropertyBrowser(
                    StaticPropertyBrowserManager::new(metadata, root)?,
                );
                self.refresh_polling_demand();
            }
            AppEvent::ResourceManagerHistory(history) => {
                self.history.add_resource_entry(history);
            }
            AppEvent::PropertyManagerHistory(history) => {
                self.history.add_property_entry(history);
            }
            AppEvent::OpenPerfOverview { moref, name } => {
                self.perf_generation = self.perf_generation.saturating_add(1);
                let store = new_overview_store(name, kind_label(&moref));
                self.body_pane = BodyPane::PerfOverview(PerfOverview::new(moref, store));
                self.refresh_polling_demand();
            }
            // The new values are in the shared store already. Each event leads to a drawing.
            AppEvent::PerfResult { generation } | AppEvent::PerfOverviewResult { generation } => {
                if generation != self.perf_generation {
                    debug!("Perf values of an older view. generation: {generation}");
                }
            }
        }
        Ok(())
    }

    fn build_status_lines(&self) -> Vec<Line<'_>> {
        let mut res = Vec::<Line>::with_capacity(3);

        // Get about information from the service content
        let about = &self.client.service_content().about;

        // 1. vSphere full product name
        res.push(Line::from(vec![
            "vSphere: ".yellow(),
            about.full_name.clone().gray(),
        ]));

        // 2. vSphere system UUID
        if let Some(ref uuid) = about.instance_uuid {
            res.push(Line::from(vec![
                "vSphere UUID: ".yellow(),
                uuid.clone().gray(),
            ]));
        } else {
            res.push(Line::from(vec!["vSphere UUID: ".yellow(), "N/A".gray()]));
        }

        // 3. Used API version and wire format (JSON vs SOAP)
        let wire = match self.client.transport() {
            Transport::Json => "JSON",
            Transport::Soap => "SOAP",
        };
        res.push(Line::from(vec![
            "API Version: ".yellow(),
            self.client.api_release().gray(),
            " (".gray(),
            wire.gray(),
            ")".gray(),
        ]));

        if let Some(label) = self.link.label() {
            res.push(Line::from(label.red()));
        }

        res
    }

    /// The most important trouble, for the caption.
    fn state_label(&mut self) -> Option<Span<'static>> {
        if self.checking {
            return Some("asking the server…".yellow());
        }
        if let Some(label) = self.link.label() {
            return Some(label.red());
        }
        let live = self.body_pane.live()?;
        let label = live.label()?;
        Some(match live.loading_for() {
            Some(time) if time >= PATIENCE => format!("{label} Ctrl-R: retry").yellow(),
            _ => label.yellow(),
        })
    }

    /// In the top left corner of the pane, also when the header is hidden.
    fn render_state(&mut self, frame: &mut Frame, body_area: Rect) {
        let Some(label) = self.state_label() else {
            return;
        };
        let label = Line::from(vec![" ".into(), label, " ".into()]);
        let width = (label.width() as u16).min(body_area.width.saturating_sub(2));
        let area = Rect::new(body_area.x + 1, body_area.y, width, body_area.height.min(1));
        frame.render_widget(label, area);
    }

    fn draw(&mut self, frame: &mut Frame) {
        let vertical = Layout::vertical([
            Constraint::Length(header_constraint_len(self.header_hidden)),
            Constraint::Fill(1),
        ]);
        let [top_area, body_area] = vertical.areas(frame.area());

        self.render_header(frame, top_area);

        self.body_pane.render(frame, body_area);
        self.render_state(frame, body_area);

        // Draw search popup if active
        if self.search_state.is_active() {
            self.search_state.render(frame);
        }
        if self.resource_selection_state.is_active() {
            self.resource_selection_state.render(frame);
        }
        if self.vm_action_ui.is_active() {
            self.vm_action_ui.render(frame);
        }
        if self.vm_summary_ui.is_active() {
            self.vm_summary_ui.render(frame);
        }
        if self.host_summary_ui.is_active() {
            self.host_summary_ui.render(frame);
        }
        if let Some(ref msg) = self.error_popup {
            vm_action_ui::render_error_popup(frame, msg);
        }
    }

    fn render_header(&mut self, frame: &mut Frame, top_area: Rect) {
        let horizontal = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(16),
            Constraint::Length(16),
            Constraint::Length(21),
        ]);
        let [status_area, expand_area, help_area, logo_area] = horizontal.areas(top_area);

        // Render statuses
        let status_lines: Vec<Line> = self.build_status_lines();
        let status_paragraph = ratatui::widgets::Paragraph::new(status_lines)
            .style(ratatui::style::Style::default().fg(ratatui::style::Color::Green));
        frame.render_widget(status_paragraph, status_area);

        let (expand_hints, help_hints) = self.body_pane.get_hints();
        // Render expand hints
        let expand_lines = hints::decorate_hints(expand_hints);
        let expand_paragraph = ratatui::widgets::Paragraph::new(expand_lines)
            .style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan));
        frame.render_widget(expand_paragraph, expand_area);

        // Render help hints
        let help_lines = hints::decorate_hints(help_hints);
        let help_paragraph = ratatui::widgets::Paragraph::new(help_lines)
            .style(ratatui::style::Style::default().fg(ratatui::style::Color::Yellow));
        frame.render_widget(help_paragraph, help_area);

        // Render ASCII art logo
        let logo_paragraph = ratatui::widgets::Paragraph::new(ASCII_ART)
            .style(ratatui::style::Style::default().fg(ratatui::style::Color::Cyan))
            .alignment(ratatui::layout::Alignment::Left);
        frame.render_widget(logo_paragraph, logo_area);
    }

    fn handle_terminal_event(&mut self, event: &CrosstermEvent) -> anyhow::Result<()> {
        if let CrosstermEvent::Key(key) = event
            && key.kind == KeyEventKind::Press
        {
            if matches!(key.code, KeyCode::Char('c') if key.modifiers == crossterm::event::KeyModifiers::CONTROL)
            {
                self.events.send(AppEvent::Quit);
                return Ok(());
            }

            if matches!(key.code, KeyCode::Char('z'))
                && header_toggle_applies(self.search_state.is_active())
            {
                self.header_hidden = !self.header_hidden;
                return Ok(());
            }

            // Not into the search field either, and never the `r` of the resource types.
            if key.code == KeyCode::Char('r')
                && key.modifiers == crossterm::event::KeyModifiers::CONTROL
            {
                self.reconnect();
                return Ok(());
            }

            if self.error_popup.is_some() {
                if vm_action_ui::error_popup_handle_key(key) {
                    self.error_popup = None;
                }
                return Ok(());
            }

            if self.host_summary_ui.is_active() {
                match self.host_summary_ui.handle_key(key) {
                    HostSummaryKeyOutcome::Ignored => {}
                    HostSummaryKeyOutcome::Consumed => {
                        return Ok(());
                    }
                    HostSummaryKeyOutcome::Close => {
                        self.refresh_polling_demand();
                        return Ok(());
                    }
                }
            }

            if self.vm_summary_ui.is_active() {
                match self.vm_summary_ui.handle_key(key) {
                    VmSummaryKeyOutcome::Ignored => {}
                    VmSummaryKeyOutcome::Consumed => {
                        return Ok(());
                    }
                    VmSummaryKeyOutcome::Close => {
                        self.refresh_polling_demand();
                        return Ok(());
                    }
                }
            }

            if self.vm_action_ui.is_active() {
                match self.vm_action_ui.handle_key(key) {
                    VmActionKeyOutcome::Ignored => {}
                    VmActionKeyOutcome::Consumed | VmActionKeyOutcome::Close => {
                        return Ok(());
                    }
                    VmActionKeyOutcome::Execute { vm, action } => {
                        let op_id = self.next_op_id();
                        self.vm_action_pending_execute = Some(op_id);
                        let req = OperationRequest::ExecuteInventoryOperation {
                            op_id,
                            op: InventoryOperation::Vm { vm, action },
                        };
                        if self.submit_op(req).is_err() {
                            self.vm_action_pending_execute = None;
                            self.error_popup = Some(
                                "Could not queue VM power action (ops worker unavailable).".into(),
                            );
                        }
                        return Ok(());
                    }
                }
            }

            if self.search_state.is_active() && self.search_state.handle_key(key, &mut self.events)
            {
                return Ok(());
            }

            if self.resource_selection_state.is_active()
                && self
                    .resource_selection_state
                    .handle_key(key, &mut self.events)
            {
                return Ok(());
            }

            let key_outcome = self.body_pane.handle_key(key, &mut self.events)?;
            if key_outcome.action == Some(PaneAction::Back) {
                self.back()?;
                return Ok(());
            }
            if key_outcome.new_perf_view {
                self.perf_generation = self.perf_generation.saturating_add(1);
            }
            if key_outcome.handled {
                self.refresh_polling_demand();
                return Ok(());
            }

            match key.code {
                KeyCode::Char('q') => self.events.send(AppEvent::Quit),
                KeyCode::Char('r') => self.events.send(AppEvent::OpenResourceSelection),
                KeyCode::Backspace => self.back()?,
                _ => {}
            }
        }
        Ok(())
    }

    fn replace_with_resource_browser(&mut self, resource_type: ResourceType) -> anyhow::Result<()> {
        let res_mgr = ResourceManager::new(self.source.clone(), resource_type)?;
        self.perf_generation = self.perf_generation.saturating_add(1);
        self.body_pane = BodyPane::ResourceBrowser(Box::new(res_mgr));
        Ok(())
    }

    fn back(&mut self) -> anyhow::Result<()> {
        if let Some(entry) = self.history.pop() {
            match entry {
                History::Resource(record) => match self.body_pane {
                    BodyPane::ResourceBrowser(ref mut resource_mgr) => {
                        resource_mgr.load_history_record(record)?;
                        self.perf_generation = self.perf_generation.saturating_add(1);
                    }
                    BodyPane::PropertyBrowser(_)
                    | BodyPane::StaticPropertyBrowser(_)
                    | BodyPane::PerfOverview(_) => {
                        self.perf_generation = self.perf_generation.saturating_add(1);
                        self.body_pane = BodyPane::ResourceBrowser(Box::new(
                            ResourceManager::from_history_record(record, self.source.clone())?,
                        ));
                    }
                },
                History::Property(record) => match record {
                    PropertyHistoryRecord::Managed { obj, state } => {
                        self.body_pane = BodyPane::PropertyBrowser(PropertyBrowserManager::new(
                            self.source.clone(),
                            obj,
                            Some(state),
                        )?);
                    }
                    PropertyHistoryRecord::Static {
                        metadata,
                        root,
                        state,
                    } => match &mut self.body_pane {
                        BodyPane::ResourceBrowser(_)
                        | BodyPane::PropertyBrowser(_)
                        | BodyPane::PerfOverview(_) => {
                            self.body_pane = BodyPane::StaticPropertyBrowser(
                                StaticPropertyBrowserManager::from_history(metadata, root, state)?,
                            );
                        }
                        BodyPane::StaticPropertyBrowser(static_mgr) => {
                            static_mgr.load_history_record(metadata, root, state)?;
                        }
                    },
                },
            }
            self.refresh_polling_demand();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::PerfDemandState;
    use crate::perf_worker::PerfRequest;
    use crate::resource_browser::perf::new_perf_snapshot_share;
    use vim_rs::types::enums::MoTypesEnum;
    use vim_rs::types::structs::ManagedObjectReference;

    fn vm(id: &str) -> ManagedObjectReference {
        ManagedObjectReference {
            r#type: MoTypesEnum::VirtualMachine,
            value: id.into(),
        }
    }

    #[test]
    fn perf_demand_matches_only_when_generation_entities_and_snapshot_match() {
        let shared_snapshot = new_perf_snapshot_share();
        let same = PerfDemandState::from_request(&PerfRequest::Table {
            generation: 7,
            entities: vec![vm("vm-1"), vm("vm-2")],
            snapshot: shared_snapshot.clone(),
        });
        let same_again = PerfDemandState::from_request(&PerfRequest::Table {
            generation: 7,
            entities: vec![vm("vm-1"), vm("vm-2")],
            snapshot: shared_snapshot,
        });
        let different_entities = PerfDemandState::from_request(&PerfRequest::Table {
            generation: 7,
            entities: vec![vm("vm-1")],
            snapshot: new_perf_snapshot_share(),
        });

        assert!(same.matches(&same_again));
        assert!(!same.matches(&different_entities));
    }

    #[test]
    fn perf_demand_distinguishes_pause_state_and_generation() {
        let paused = PerfDemandState::paused(3);
        let same_paused = PerfDemandState::paused(3);
        let different_generation = PerfDemandState::paused(4);
        let active = PerfDemandState::from_request(&PerfRequest::Table {
            generation: 3,
            entities: vec![vm("vm-1")],
            snapshot: new_perf_snapshot_share(),
        });

        assert!(paused.matches(&same_paused));
        assert!(!paused.matches(&different_generation));
        assert!(!paused.matches(&active));
    }

    #[test]
    fn header_height_follows_visibility_and_search_blocks_the_toggle() {
        assert_eq!(super::header_constraint_len(false), 5);
        assert_eq!(super::header_constraint_len(true), 0);
        assert!(super::header_toggle_applies(false));
        assert!(!super::header_toggle_applies(true));
    }

    #[test]
    fn back_does_not_assign_header_hidden() {
        let source = include_str!("app.rs");
        let start = source.find("fn back(").expect("back");
        let body = &source[start..];
        let end = body.find("\n}\n").expect("end of impl");
        assert!(
            !body[..end].contains("header_hidden"),
            "back() must leave the header flag alone"
        );
    }
}

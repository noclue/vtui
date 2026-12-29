use super::events;
use crate::event::{AppEvent, EventHandler};
use crate::live::{Applied, LiveSource, LiveView, Prepared, Target};
use crate::perf_worker::PerfRequest;
use crate::resource_browser::cluster::ClusterDetails;
use crate::resource_browser::data_loaders::{LiveTable, load, load_prepared, property_target};
use crate::resource_browser::datastore::{DatastoreDetails, get_datastore_hosts};
use crate::resource_browser::hints::{HELP_HINTS, HELP_HINTS_EVENTS, get_expand_hint};
use crate::resource_browser::host::Host;
use crate::resource_browser::network::NetworkDetails;
use crate::resource_browser::perf::{PerfSnapshotShare, new_perf_snapshot_share};
use crate::resource_browser::resource_table::ResourceTableWidget;
use crate::resource_browser::tabular_data::TableDataSource;
use crate::resource_browser::task::{TaskInfo, ensure_task_descriptions_initialized};
use crate::resource_browser::vm::VmData;
use crate::resource_type::ResourceType;
use anyhow::anyhow;
use crossterm::event::{KeyCode, KeyEvent};
use log::{debug, info};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::TableState;
use std::time::Instant;
use vim_rs::core::error::Result as HubResult;
use vim_rs::types::enums::MoTypesEnum;
use vim_rs::types::structs::ManagedObjectReference;

pub struct ResourceManager {
    /// Where new tables get their data.
    source: LiveSource,
    /// Data source for the table view.
    resources: Box<dyn TableDataSource>,
    /// Keeps `resources` up to date.
    live: LiveView,
    /// Ratatui Table state for managing the current selection and scroll position.
    table_state: TableState,
    /// Parent object reference for the current view when expanding a sub collection e.g. VMs in host.
    parent: Option<(ManagedObjectReference, String)>,
    /// Table state from the history, until the table has enough rows for it.
    pending_table_state: Option<(usize, Option<usize>)>, // (offset, selected_index)
    /// Live CPU/mem % samples for VM/Host sparklines (visible rows).
    perf_snapshot: PerfSnapshotShare,
    /// Inner height of the table block last render (`body_area.height - 2`); used for visible-row perf queries.
    last_table_inner_height: u16,
}

/// Result of [`ResourceManager::handle_key`]: `new_perf_view` means table source changed (expand, etc.).
#[derive(Debug, Clone, Copy)]
pub struct ResourceBrowserKeyResult {
    pub handled: bool,
    pub new_perf_view: bool,
}

#[derive(Debug)]
pub struct HistoryRecord {
    resource_type: ResourceType,
    parent: Option<(ManagedObjectReference, String)>,
    selected_index: Option<usize>,
    offset: usize,
    search_filter: Option<String>,
    sort: Option<(usize, bool)>,
}

impl HistoryRecord {
    pub(crate) fn from_current_state(resource_mgr: &ResourceManager) -> Self {
        let table_state = &resource_mgr.table_state;
        let (offset, selected_index) = resource_mgr
            .pending_table_state
            .unwrap_or((table_state.offset(), table_state.selected()));
        Self {
            resource_type: resource_mgr.resource_type(),
            parent: resource_mgr.parent.clone(),
            selected_index,
            offset,
            search_filter: resource_mgr.resources.get_filter(),
            sort: resource_mgr.resources.get_sort_setting(),
        }
    }
}

impl ResourceManager {
    /// Opens the table of all objects of this type. The rows arrive in the background.
    pub fn new(source: LiveSource, resource_type: ResourceType) -> anyhow::Result<Self> {
        debug!(
            "Creating resource manager for resource type: {}",
            resource_type
        );
        let LiveTable { table, live } = Self::load_from_container(&source, resource_type)?;
        Ok(Self {
            source,
            resources: table,
            live,
            table_state: TableState::default(),
            parent: None,
            pending_table_state: None,
            perf_snapshot: new_perf_snapshot_share(),
            last_table_inner_height: 0,
        })
    }

    pub fn from_history_record(record: HistoryRecord, source: LiveSource) -> anyhow::Result<Self> {
        debug!(
            "Creating resource manager from history record. Resource type: {}",
            record.resource_type
        );
        let LiveTable { table, live } = Self::load_record(&source, &record)?;
        let mut mgr = Self {
            source,
            resources: table,
            live,
            table_state: TableState::default(),
            parent: None,
            pending_table_state: None,
            perf_snapshot: new_perf_snapshot_share(),
            last_table_inner_height: 0,
        };
        mgr.apply_history_settings(record);
        Ok(mgr)
    }

    pub fn load_history_record(&mut self, record: HistoryRecord) -> anyhow::Result<()> {
        let table = Self::load_record(&self.source, &record)?;
        self.apply_new_table_source(table);
        self.apply_history_settings(record);
        Ok(())
    }

    fn load_record(source: &LiveSource, record: &HistoryRecord) -> anyhow::Result<LiveTable> {
        match &record.parent {
            Some((parent, _)) => Self::load_parent_collection(source, record.resource_type, parent),
            None => Self::load_from_container(source, record.resource_type),
        }
    }

    fn apply_history_settings(&mut self, record: HistoryRecord) {
        self.parent = record.parent;
        self.pending_table_state = Some((record.offset, record.selected_index));
        self.resources.set_filter(record.search_filter);
        if let Some((column, descending)) = record.sort {
            self.resources.set_sort_setting(column, descending);
        } else {
            self.resources.set_sort_column(None);
        }
        self.resources.invalidate();
    }

    /// Takes over what the hub has sent.
    pub fn apply(&mut self, deadline: Instant) -> HubResult<Applied> {
        let applied = self.live.apply(deadline);
        match &applied {
            Ok(applied) if applied.changed || applied.synced => {
                self.resources.invalidate();
                self.restore_table_state(applied.synced);
            }
            Ok(_) => {}
            // Some updates may have been applied before it.
            Err(_) => self.resources.invalidate(),
        }
        applied
    }

    /// The rows arrive in batches, so the old position may not exist yet.
    fn restore_table_state(&mut self, complete: bool) {
        if let Some((offset, selected)) = self.pending_table_state {
            let (state, done) = restored_position(offset, selected, self.resources.len(), complete);
            self.table_state = state;
            if done {
                self.pending_table_state = None;
            }
        }
    }

    pub fn live(&mut self) -> &mut LiveView {
        &mut self.live
    }

    pub fn save_state(&mut self, events: &mut EventHandler) {
        let record = HistoryRecord::from_current_state(self);
        events.send(AppEvent::ResourceManagerHistory(record));
    }
    pub fn set_filter(&mut self, filter: Option<String>) {
        self.pending_table_state = None;
        self.resources.set_filter(filter)
    }

    pub fn resource_type(&self) -> ResourceType {
        self.resources.resource_type()
    }

    pub fn render(&mut self, frame: &mut Frame, body_area: Rect) {
        self.last_table_inner_height = body_area.height.saturating_sub(2);
        if matches!(
            self.resource_type(),
            ResourceType::VirtualMachine | ResourceType::Host
        ) {
            self.resources
                .set_perf_snapshot(Some(self.perf_snapshot.clone()));
        } else {
            self.resources.set_perf_snapshot(None);
        }
        let table = ResourceTableWidget::new(self.resources.as_mut(), &self.parent);
        frame.render_stateful_widget(table, body_area, &mut self.table_state);
    }

    /// Build a [`PerfRequest`] from current visible state (does not contact the worker).
    pub fn perf_request(&mut self, generation: u64) -> PerfRequest {
        let entities = if matches!(
            self.resource_type(),
            ResourceType::VirtualMachine | ResourceType::Host
        ) {
            self.visible_managed_object_refs()
        } else {
            vec![]
        };
        PerfRequest::Table {
            generation,
            entities,
            snapshot: self.perf_snapshot.clone(),
        }
    }

    fn visible_managed_object_refs(&mut self) -> Vec<ManagedObjectReference> {
        let n = self.resources.len();
        if n == 0 {
            return vec![];
        }
        let visible_rows = if self.last_table_inner_height > 2 {
            (self.last_table_inner_height as usize)
                .saturating_sub(1)
                .max(1)
        } else {
            n.min(64)
        };
        let offset = self.table_state.offset().min(n.saturating_sub(1));
        let end = (offset + visible_rows).min(n);
        let mut out = Vec::new();
        for i in offset..end {
            if let Some((m, _)) = self.resources.item_at_index(i) {
                out.push(m);
            }
        }
        out
    }

    pub fn handle_key(
        &mut self,
        key: &KeyEvent,
        events: &mut EventHandler,
    ) -> anyhow::Result<ResourceBrowserKeyResult> {
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.pending_table_state = None;
                self.table_state.scroll_down_by(1);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.pending_table_state = None;
                self.table_state.scroll_up_by(1);
            }

            KeyCode::Char(c) if c.is_ascii_digit() && c != '0' => {
                // Convert char to column index (0-based)
                let column_idx = c.to_digit(10).unwrap() as usize - 1;
                self.pending_table_state = None;
                self.resources.set_sort_column(Some(column_idx));
            }
            KeyCode::Char('0') => {
                self.pending_table_state = None;
                self.resources.set_sort_column(None);
            }

            // Add shortcut keys to sub-collections - (n)etwork, (d)atastore, (h)ost, (v)m, (t)ask, (e)vent
            KeyCode::Char(c @ ('n' | 'd' | 'h' | 'v' | 't' | 'e')) => {
                let resource_type = match c {
                    'n' => ResourceType::Network,
                    'd' => ResourceType::Datastore,
                    'h' => ResourceType::Host,
                    'v' => ResourceType::VirtualMachine,
                    't' => ResourceType::Task,
                    _ => ResourceType::Event,
                };
                let new_view = self.expand_collection(resource_type, events)?;
                return Ok(ResourceBrowserKeyResult {
                    handled: true,
                    new_perf_view: new_view,
                });
            }
            KeyCode::Char('s') if self.resource_type() == ResourceType::VirtualMachine => {
                if let Some((vm_ref, _)) = self.selected_item() {
                    let label = format!("{}:{}", vm_ref.r#type.as_str(), vm_ref.value);
                    debug!(
                        target: "vm_summary",
                        "vm summary: key 's' open vm={label}"
                    );
                    events.send(AppEvent::OpenVmSummary(vm_ref));
                }
            }
            KeyCode::Char('s') if self.resource_type() == ResourceType::Host => {
                if let Some((host_ref, _)) = self.selected_item() {
                    let label = format!("{}:{}", host_ref.r#type.as_str(), host_ref.value);
                    debug!(
                        target: "host_summary",
                        "host summary: key 's' open host={label}"
                    );
                    events.send(AppEvent::OpenHostSummary(host_ref));
                }
            }
            KeyCode::Char('x') if self.resource_type() == ResourceType::VirtualMachine => {
                if let Some((vm_ref, _)) = self.selected_item() {
                    events.send(AppEvent::OpenVmActions(vm_ref));
                }
            }
            KeyCode::Char('p')
                if matches!(
                    self.resource_type(),
                    ResourceType::VirtualMachine | ResourceType::Host
                ) =>
            {
                if let Some((moref, name)) = self.selected_item() {
                    self.save_state(events);
                    events.send(AppEvent::OpenPerfOverview { moref, name });
                }
                return Ok(ResourceBrowserKeyResult {
                    handled: true,
                    new_perf_view: false,
                });
            }
            KeyCode::Char('/') => events.send(AppEvent::OpenSearch),
            KeyCode::Esc => self.set_filter(None),
            KeyCode::Enter => {
                if self.resource_type() == ResourceType::Event {
                    if let Some(sel) = self.table_state.selected()
                        && let Some(payload) = self.resources.take_event_browser_payload_at(sel)
                    {
                        self.save_state(events);
                        events.send(AppEvent::LoadEventProperties(Box::new(payload)));
                    }
                } else if let Some((selected_id, _)) = self.selected_item() {
                    self.save_state(events);
                    events.send(AppEvent::LoadProperties(selected_id));
                }
            }
            _ => {
                return Ok(ResourceBrowserKeyResult {
                    handled: false,
                    new_perf_view: false,
                });
            }
        }
        Ok(ResourceBrowserKeyResult {
            handled: true,
            new_perf_view: false,
        })
    }
    pub(crate) fn load_resource_type(
        &mut self,
        resource_type: ResourceType,
        events: &mut EventHandler,
    ) -> anyhow::Result<()> {
        let table = Self::load_from_container(&self.source, resource_type)?;
        // Save the current navigation state
        self.save_state(events);
        self.parent = None;
        self.apply_new_table_source(table);
        Ok(())
    }

    /// Returns hints tuple for the current resource type. First element are the left column hints,
    /// second element are the right column hints.
    pub fn get_hints(&self) -> (&'static [&'static str], &'static [&'static str]) {
        let help = if self.resource_type() == ResourceType::Event {
            HELP_HINTS_EVENTS
        } else {
            HELP_HINTS
        };
        (get_expand_hint(self.resource_type()), help)
    }

    /// Returns `true` if the table source was replaced (caller should bump perf generation).
    fn expand_collection(
        &mut self,
        resource_type: ResourceType,
        events: &mut EventHandler,
    ) -> anyhow::Result<bool> {
        // Read the id of the currently selected resource
        let Some((parent_id, parent_name)) = self.selected_item() else {
            return Ok(false);
        };
        info!(
            "Expanding collection: resource: {}, parent: {} [{:?}]",
            resource_type, parent_name, parent_id
        );
        let table = match Self::load_parent_collection(&self.source, resource_type, &parent_id) {
            Ok(table) => table,
            Err(err) if err.is::<UnsupportedExpansion>() => {
                debug!("Ignoring unsupported expansion: {err}");
                return Ok(false);
            }
            Err(err) => return Err(err),
        };
        // Only now, or the history gets an entry for a view that never opened.
        self.save_state(events);
        self.apply_new_table_source(table);
        self.parent = Some((parent_id, parent_name));
        Ok(true)
    }

    fn selected_item(&mut self) -> Option<(ManagedObjectReference, String)> {
        let selected = self.table_state.selected()?;
        let (selected_id, selected_name) = self.resources.item_at_index(selected)?;
        Some((selected_id, selected_name))
    }

    /// Fails with [`UnsupportedExpansion`] before anything is sent.
    fn load_parent_collection(
        source: &LiveSource,
        resource_type: ResourceType,
        parent: &ManagedObjectReference,
    ) -> anyhow::Result<LiveTable> {
        use MoTypesEnum::{
            ClusterComputeResource, Datastore, DistributedVirtualPortgroup, HostSystem, Network,
            OpaqueNetwork, VirtualMachine,
        };
        match (resource_type, &parent.r#type) {
            (
                ResourceType::VirtualMachine,
                HostSystem | Datastore | Network | DistributedVirtualPortgroup | OpaqueNetwork,
            ) => load::<VmData>(source, property_target(parent, "vm")),
            (ResourceType::VirtualMachine, ClusterComputeResource) => {
                load::<VmData>(source, Target::Container(parent.clone()))
            }
            (
                ResourceType::Host,
                ClusterComputeResource | Network | DistributedVirtualPortgroup | OpaqueNetwork,
            ) => load::<Host>(source, property_target(parent, "host")),
            (ResourceType::Host, Datastore) => {
                let datastore = parent.clone();
                load_prepared::<Host, _>(source, |mut requests| async move {
                    let hosts = requests
                        .retry(|client| get_datastore_hosts(client, &datastore))
                        .await?;
                    Ok(Target::List(hosts).into())
                })
            }
            (ResourceType::Datastore, ClusterComputeResource | HostSystem) => {
                load::<DatastoreDetails>(source, property_target(parent, "datastore"))
            }
            (ResourceType::Network, ClusterComputeResource | HostSystem) => {
                load::<NetworkDetails>(source, property_target(parent, "network"))
            }
            (
                ResourceType::Task,
                ClusterComputeResource
                | HostSystem
                | VirtualMachine
                | Datastore
                | Network
                | DistributedVirtualPortgroup
                | OpaqueNetwork,
            ) => Self::load_tasks(source, parent),
            (ResourceType::Event, VirtualMachine | HostSystem | Datastore) => {
                events::create_entity_event_view(source, parent)
            }
            _ => Err(UnsupportedExpansion {
                resource_type,
                parent_type: parent.r#type.as_str().to_string(),
            }
            .into()),
        }
    }

    fn load_tasks(
        source: &LiveSource,
        object: &ManagedObjectReference,
    ) -> anyhow::Result<LiveTable> {
        let target = property_target(object, "recentTask");
        load_prepared::<TaskInfo, _>(source, |mut requests| async move {
            requests.retry(ensure_task_descriptions_initialized).await?;
            Ok(Prepared::from(target))
        })
    }

    fn load_from_container(
        source: &LiveSource,
        resource_type: ResourceType,
    ) -> anyhow::Result<LiveTable> {
        let content = source.client.service_content();
        let all = Target::Container(content.root_folder.clone());
        match resource_type {
            ResourceType::VirtualMachine => load::<VmData>(source, all),
            ResourceType::Host => load::<Host>(source, all),
            ResourceType::Datastore => load::<DatastoreDetails>(source, all),
            ResourceType::Cluster => load::<ClusterDetails>(source, all),
            ResourceType::Network => load::<NetworkDetails>(source, all),
            ResourceType::Task => {
                let Some(task_manager) = &content.task_manager else {
                    return Err(anyhow!("Task manager not available"));
                };
                Self::load_tasks(source, task_manager)
            }
            ResourceType::Event => events::create_global_event_view(source),
        }
    }

    /// Dropping the old `live` closes the old view on the server, in the background.
    fn apply_new_table_source(&mut self, LiveTable { table, live }: LiveTable) {
        self.table_state = TableState::default();
        self.pending_table_state = None;
        self.resources = table;
        self.live = live;
        if !matches!(
            self.resources.resource_type(),
            ResourceType::VirtualMachine | ResourceType::Host
        ) && let Ok(mut g) = self.perf_snapshot.write()
        {
            g.clear();
        }
    }
}

/// The position from the history as far as `len` rows allow it, and whether that is final.
fn restored_position(
    offset: usize,
    selected: Option<usize>,
    len: usize,
    complete: bool,
) -> (TableState, bool) {
    let last = len.saturating_sub(1);
    let state = TableState::default()
        .with_offset(offset.min(last))
        .with_selected(selected.map(|selected| selected.min(last)));
    let long_enough = offset.max(selected.unwrap_or(0)) < len;
    (state, complete || long_enough)
}

#[derive(Debug, thiserror::Error)]
#[error("Cannot expand {resource_type} from parent type {parent_type}")]
pub struct UnsupportedExpansion {
    resource_type: ResourceType,
    parent_type: String,
}

#[cfg(test)]
mod tests {
    use super::restored_position;

    #[test]
    fn the_old_position_waits_for_enough_rows() {
        let (state, done) = restored_position(490, Some(500), 100, false);
        assert_eq!(
            (state.offset(), state.selected(), done),
            (99, Some(99), false)
        );
        let (state, done) = restored_position(490, Some(500), 501, false);
        assert_eq!(
            (state.offset(), state.selected(), done),
            (490, Some(500), true)
        );
    }

    #[test]
    fn the_old_position_ends_with_the_first_complete_state() {
        let (state, done) = restored_position(490, Some(500), 450, true);
        assert_eq!(
            (state.offset(), state.selected(), done),
            (449, Some(449), true)
        );
        let (state, done) = restored_position(0, None, 0, true);
        assert_eq!((state.offset(), state.selected(), done), (0, None, true));
    }
}

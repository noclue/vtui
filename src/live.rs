//! Live data from the vim_rs update hub, applied on the UI task.
//!
//! The hub runs in a tokio task and parses the server's answers there. It never touches the caches
//! that we draw. It writes to a [`Mailbox`], and [`LiveView::apply`] reads that on the UI task,
//! between two frames. So row positions can't change between a draw and the next key.

use crate::event::{AppEvent, Event};
use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc, watch};
use vim_rs::core::client::{self, VimClientHandle};
use vim_rs::core::error::{Error, Result};
use vim_rs::core::hub::{CacheId, Hub, HubBuilder, HubStatus};
use vim_rs::core::pc_cache::Cache;
use vim_rs::mo::EventHistoryCollector;
use vim_rs::types::structs::{ManagedObjectReference, ObjectSpec, ObjectUpdate, PropertySpec};

/// Objects per step. One step takes well below a millisecond.
const STEP: usize = 32;

/// For the plain requests of a view. Without it, a request to a silent server never returns.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Starts a hub, and reports each change of its state as [`AppEvent::HubStatus`] with `number`.
pub fn start_hub(
    client: &VimClientHandle,
    number: u64,
    events: mpsc::UnboundedSender<Event>,
) -> Result<Hub> {
    // Only the simulator needs this. It costs a new start of all caches for each new one.
    let is_simulator = client
        .service_content()
        .about
        .full_name
        .contains("govmomi simulator");
    let hub = HubBuilder::new(client.clone())
        .cancel_wait_on_filter_change(is_simulator)
        // Never. The table stays on the screen, and is up to date again after the outage.
        .give_up_after(Duration::MAX)
        .spawn()?;
    let mut changes = hub.changes();
    tokio::spawn(async move {
        let mut last = std::mem::discriminant(&HubStatus::Working);
        loop {
            // Returns for each batch of updates too, but only another state is news for the UI.
            let status = changes.next().await;
            let state = std::mem::discriminant(&status);
            let ended = matches!(status, HubStatus::Ended(_));
            if state != last {
                last = state;
                let event = AppEvent::HubStatus {
                    hub: number,
                    status,
                };
                if events.send(Event::App(Box::new(event))).is_err() {
                    return;
                }
            }
            if ended {
                return;
            }
        }
    });
    Ok(hub)
}

/// What a view needs to get live data. Cheap to clone.
#[derive(Clone)]
pub struct LiveSource {
    pub hub: Hub,
    pub client: VimClientHandle,
    pub events: mpsc::UnboundedSender<Event>,
    /// Tells the main loop that a mailbox has something. All views share it.
    pub wake: Arc<Notify>,
}

/// The objects that a view shows.
pub enum Target {
    /// All objects of the cache's type in this container and below.
    Container(ManagedObjectReference),
    List(Vec<ManagedObjectReference>),
    Objects(Vec<ObjectSpec>),
}

/// The result of the plain requests that some views make first.
pub struct Prepared {
    pub target: Target,
    /// Removed from the server together with the view.
    pub event_collector: Option<ManagedObjectReference>,
}

impl From<Target> for Prepared {
    fn from(target: Target) -> Self {
        Self {
            target,
            event_collector: None,
        }
    }
}

enum Message {
    Updates(Vec<ObjectUpdate>),
    BeginResync,
    EndResync,
    Synced,
    Failed(Error),
}

/// The hub's side: it gets this instead of the real cache.
struct Mailbox {
    spec: PropertySpec,
    messages: mpsc::UnboundedSender<Message>,
    wake: Arc<Notify>,
}

impl Mailbox {
    fn send(&self, message: Message) {
        // Fails only when the view is closed, and then nobody needs the message.
        let _ = self.messages.send(message);
        self.wake.notify_one();
    }
}

impl Cache for Mailbox {
    fn prop_spec(&self) -> Result<PropertySpec> {
        // `PropertySpec` isn't `Clone`.
        Ok(PropertySpec {
            r#type: self.spec.r#type.clone(),
            all: self.spec.all,
            path_set: self.spec.path_set.clone(),
        })
    }
    fn process_update(&mut self, updates: Vec<ObjectUpdate>) -> Result<()> {
        self.send(Message::Updates(updates));
        Ok(())
    }
    // The others have empty defaults. Without them, deleted objects stay after an outage.
    fn begin_resync(&mut self) {
        self.send(Message::BeginResync);
    }
    fn end_resync(&mut self) -> Result<()> {
        self.send(Message::EndResync);
        Ok(())
    }
    fn on_synced(&mut self) {
        self.send(Message::Synced);
    }
    fn on_error(&mut self, error: &Error) {
        self.send(Message::Failed(error.clone()));
    }
}

/// The UI's side: owns the real cache.
struct LiveCache {
    cache: Box<dyn Cache>,
    messages: mpsc::UnboundedReceiver<Message>,
    updates: VecDeque<ObjectUpdate>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// The cache is different now: invalidate the table and draw.
    pub changed: bool,
    /// The first complete state is there now. Reported once.
    pub synced: bool,
    /// Time ran out. Call again in the next frame.
    pub more: bool,
}

impl LiveCache {
    fn new(cache: Box<dyn Cache>, wake: Arc<Notify>) -> Result<(Self, Mailbox)> {
        let (sender, messages) = mpsc::unbounded_channel();
        let mailbox = Mailbox {
            spec: cache.prop_spec()?,
            messages: sender,
            wake,
        };
        let live = Self {
            cache,
            messages,
            updates: VecDeque::new(),
        };
        Ok((live, mailbox))
    }

    /// Applies what has arrived, in order, until the deadline. Always makes one step.
    /// An error means that this view gets no more updates.
    fn apply(&mut self, deadline: Instant) -> Result<Applied> {
        let mut applied = Applied::default();
        loop {
            if self.updates.is_empty() {
                match self.messages.try_recv() {
                    Ok(Message::Updates(updates)) => self.updates.extend(updates),
                    Ok(Message::BeginResync) => self.cache.begin_resync(),
                    Ok(Message::EndResync) => {
                        self.cache.end_resync()?;
                        applied.changed = true;
                    }
                    Ok(Message::Synced) => {
                        self.cache.on_synced();
                        applied.synced = true;
                    }
                    Ok(Message::Failed(error)) => return Err(error),
                    Err(_) => return Ok(applied),
                }
            }
            if !self.updates.is_empty() {
                let step = self.updates.len().min(STEP);
                self.cache
                    .process_update(self.updates.drain(..step).collect())?;
                applied.changed = true;
            }
            if Instant::now() >= deadline {
                applied.more = true;
                return Ok(applied);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The server doesn't have our filter yet.
    Opening,
    /// The first complete state hasn't arrived yet.
    Loading,
    Live,
    /// No more updates. What is there stays on the screen.
    Failed,
}

/// The live data of one view. Dropping it closes the view on the server, in the background.
pub struct LiveView {
    number: u64,
    started: Instant,
    stage: Stage,
    /// `None` when it has failed.
    live: Option<(LiveCache, Subscription)>,
}

impl LiveView {
    /// Never waits. `prepare` makes the plain requests that are needed before the hub can start.
    /// A failure arrives later, as [`AppEvent::ViewFailed`].
    pub fn open<F>(
        source: &LiveSource,
        cache: Box<dyn Cache>,
        prepare: impl FnOnce(Requests) -> F,
    ) -> Result<Self>
    where
        F: Future<Output = client::Result<Prepared>> + Send + 'static,
    {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let (live, mailbox) = LiveCache::new(cache, source.wake.clone())?;
        let (open, closed) = watch::channel(());
        let requests = Requests {
            client: source
                .client
                .with_timeout(REQUEST_TIMEOUT)
                .unwrap_or_else(|| source.client.clone()),
            hub: source.hub.clone(),
            closed: closed.clone(),
        };
        let prepare = prepare(requests);
        tokio::spawn(serve(source.clone(), number, mailbox, prepare, closed));
        Ok(Self {
            number,
            started: Instant::now(),
            stage: Stage::Opening,
            live: Some((live, Subscription { _open: open })),
        })
    }

    /// Different for each view. Events of the background task carry it.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// See [`Applied`]. After an error, the view gets no more updates.
    pub fn apply(&mut self, deadline: Instant) -> Result<Applied> {
        let Some((live, _)) = &mut self.live else {
            return Ok(Applied::default());
        };
        let applied = live.apply(deadline);
        match &applied {
            Ok(applied) if applied.synced => self.stage = Stage::Live,
            Ok(_) => {}
            Err(_) => self.fail(),
        }
        applied
    }

    pub fn set_opened(&mut self) {
        // The first updates can overtake this.
        if self.stage == Stage::Opening {
            self.stage = Stage::Loading;
        }
    }

    pub fn fail(&mut self) {
        self.stage = Stage::Failed;
        self.live = None;
    }

    /// Since the view was opened, until its first complete state is there.
    pub fn loading_for(&self) -> Option<Duration> {
        matches!(self.stage, Stage::Opening | Stage::Loading).then(|| self.started.elapsed())
    }

    /// For the border. `None` if all is well.
    pub fn label(&self) -> Option<&'static str> {
        match self.stage {
            Stage::Opening => Some("opening…"),
            Stage::Loading => Some("loading…"),
            Stage::Live => None,
            Stage::Failed => Some("no updates"),
        }
    }
}

/// Dropping it tells the background task that the view is closed.
struct Subscription {
    _open: watch::Sender<()>,
}

/// Waits until the view is closed.
async fn until_closed(closed: &mut watch::Receiver<()>) {
    // Nothing is ever sent, so this ends only when the sender is dropped.
    while closed.changed().await.is_ok() {}
}

/// Keeps a view open on the server until it is closed here.
async fn serve(
    source: LiveSource,
    view: u64,
    mailbox: Mailbox,
    prepare: impl Future<Output = client::Result<Prepared>>,
    mut closed: watch::Receiver<()>,
) {
    let send = |event| {
        let _ = source.events.send(Event::App(Box::new(event)));
    };
    // Not in a `select!`: a request that is dropped can leave an event collector behind.
    let prepared = match prepare.await {
        Ok(prepared) => prepared,
        Err(error) => {
            return send(AppEvent::ViewFailed {
                view,
                error: error.into(),
            });
        }
    };
    let added = tokio::select! {
        biased;
        () = until_closed(&mut closed) => None,
        added = add(&source.hub, mailbox, prepared.target) => Some(added),
    };
    match added {
        Some(Ok(cache)) => {
            send(AppEvent::ViewOpened { view });
            until_closed(&mut closed).await;
            if let Err(error) = source.hub.remove_cache(cache).await {
                log::debug!("Closing a view failed (ignored): {error}");
            }
        }
        Some(Err(error)) => send(AppEvent::ViewFailed { view, error }),
        // The hub removes the cache by itself.
        None => {}
    }
    if let Some(collector) = prepared.event_collector {
        destroy_event_collector(source.client, &collector).await;
    }
}

async fn add(hub: &Hub, mailbox: Mailbox, target: Target) -> Result<CacheId> {
    let mailbox = Box::new(mailbox);
    match target {
        Target::Container(container) => hub.add_container_cache(mailbox, &container).await,
        Target::List(objects) => hub.add_list_cache(mailbox, &objects).await,
        Target::Objects(objects) => hub.add_cache(mailbox, objects).await,
    }
}

pub async fn destroy_event_collector(client: VimClientHandle, collector: &ManagedObjectReference) {
    let collector = EventHistoryCollector::new(client, &collector.value);
    if let Err(error) = collector.destroy_collector().await {
        log::debug!("Removing an event collector failed (ignored): {error}");
    }
}

/// For plain requests in the background.
pub struct Requests {
    pub client: VimClientHandle,
    hub: Hub,
    closed: watch::Receiver<()>,
}

impl Requests {
    /// Tries again during an outage, like the hub, as long as somebody wants the view.
    pub async fn retry<T, F>(
        &mut self,
        mut request: impl FnMut(VimClientHandle) -> F,
    ) -> client::Result<T>
    where
        F: Future<Output = client::Result<T>>,
    {
        let mut failures = 0;
        loop {
            let error = match request(self.client.clone()).await {
                Err(error) if is_outage(&error) => error,
                result => return result,
            };
            let pause = Duration::from_secs(1 << failures.min(5)).min(Duration::from_secs(30));
            failures += 1;
            log::debug!("A view retries in {pause:?}: {error}");
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = until_closed(&mut self.closed) => return Err(error),
                _ = self.hub.ended() => return Err(error),
            }
        }
    }
}

/// The same errors as those that the hub waits out.
fn is_outage(error: &client::Error) -> bool {
    match error {
        client::Error::Transport(_) => true,
        client::Error::Http(error) => matches!(error.status(), 502..=504),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use vim_rs::types::enums::{MoTypesEnum, ObjectUpdateKindEnum};

    /// Writes down what it is told.
    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl Recorder {
        fn note(&self, text: impl Into<String>) {
            self.0.lock().unwrap().push(text.into());
        }
    }

    impl Cache for Recorder {
        fn prop_spec(&self) -> Result<PropertySpec> {
            Ok(PropertySpec {
                r#type: "VirtualMachine".into(),
                all: Some(false),
                path_set: Some(vec!["name".into()]),
            })
        }
        fn process_update(&mut self, updates: Vec<ObjectUpdate>) -> Result<()> {
            for update in updates {
                self.note(update.obj.value);
            }
            Ok(())
        }
        fn begin_resync(&mut self) {
            self.note("begin");
        }
        fn end_resync(&mut self) -> Result<()> {
            self.note("end");
            Ok(())
        }
        fn on_synced(&mut self) {
            self.note("synced");
        }
    }

    fn updates(ids: std::ops::Range<usize>) -> Vec<ObjectUpdate> {
        ids.map(|id| ObjectUpdate {
            kind: ObjectUpdateKindEnum::Enter,
            obj: ManagedObjectReference {
                r#type: MoTypesEnum::VirtualMachine,
                value: id.to_string(),
            },
            change_set: None,
            missing_set: None,
        })
        .collect()
    }

    fn live() -> (LiveCache, Mailbox, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let cache = Box::new(Recorder(log.clone()));
        let (live, mailbox) = LiveCache::new(cache, Arc::new(Notify::new())).unwrap();
        (live, mailbox, log)
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    #[test]
    fn apply_keeps_the_order_of_all_messages() {
        let (mut live, mut mailbox, log) = live();
        mailbox.process_update(updates(0..2)).unwrap();
        mailbox.on_synced();
        mailbox.begin_resync();
        mailbox.process_update(updates(2..3)).unwrap();
        mailbox.end_resync().unwrap();
        let applied = live.apply(later()).unwrap();
        assert_eq!(
            applied,
            Applied {
                changed: true,
                synced: true,
                more: false
            }
        );
        assert_eq!(
            *log.lock().unwrap(),
            ["0", "1", "synced", "begin", "2", "end"]
        );
        assert_eq!(live.apply(later()).unwrap(), Applied::default());
    }

    #[test]
    fn apply_stops_at_the_deadline_and_goes_on_later() {
        let (mut live, mut mailbox, log) = live();
        mailbox.process_update(updates(0..STEP * 2 + 1)).unwrap();
        mailbox.on_synced();
        let applied = live.apply(Instant::now()).unwrap();
        assert!(applied.changed && applied.more && !applied.synced);
        assert_eq!(log.lock().unwrap().len(), STEP);
        let applied = live.apply(later()).unwrap();
        assert!(applied.changed && applied.synced && !applied.more);
        let mut expected: Vec<_> = (0..STEP * 2 + 1).map(|id| id.to_string()).collect();
        expected.push("synced".into());
        assert_eq!(*log.lock().unwrap(), expected);
    }

    #[test]
    fn an_empty_view_is_synced_without_a_change() {
        let (mut live, mut mailbox, _) = live();
        mailbox.on_synced();
        let applied = live.apply(later()).unwrap();
        assert!(applied.synced && !applied.changed);
    }

    #[test]
    fn updates_before_an_error_are_applied() {
        let (mut live, mut mailbox, log) = live();
        mailbox.process_update(updates(0..1)).unwrap();
        mailbox.on_error(&Error::internal("broken".into()));
        assert!(live.apply(later()).is_err());
        assert_eq!(*log.lock().unwrap(), ["0"]);
    }

    #[tokio::test]
    async fn every_mailbox_message_wakes_the_main_loop() {
        let (_live, mut mailbox, _) = live();
        mailbox.on_synced();
        tokio::time::timeout(Duration::from_secs(5), mailbox.wake.notified())
            .await
            .expect("woken");
    }
}

use crate::live::{LiveSource, LiveView, Prepared, Requests, Target};
use crate::resource_browser::indexed_cache::IndexedCache;
use crate::resource_browser::tabular_data::{InventoryRowBuilder, TableDataSource, TabularData};
use std::future::Future;
use std::sync::{Arc, RwLock};
use vim_rs::core::client::Result as ClientResult;
use vim_rs::core::pc_cache::{Cacheable, ObjectCache, ReadWriteCacheProxy};
use vim_rs::core::pc_helpers::BoxableError;
use vim_rs::types::structs::{ManagedObjectReference, ObjectSpec, SelectionSpec, TraversalSpec};

/// A table, and what keeps it up to date.
pub(crate) struct LiveTable {
    pub(crate) table: Box<dyn TableDataSource>,
    pub(crate) live: LiveView,
}

/// Opens an empty table. The rows arrive in the background.
pub(crate) fn load<T: TabularData + Cacheable + InventoryRowBuilder + Send + Sync + 'static>(
    source: &LiveSource,
    target: Target,
) -> anyhow::Result<LiveTable>
where
    <T as TryFrom<vim_rs::types::structs::ObjectUpdate>>::Error: BoxableError,
{
    load_prepared::<T, _>(source, |_| std::future::ready(Ok(target.into())))
}

/// Like [`load`], but makes plain requests first.
pub(crate) fn load_prepared<
    T: TabularData + Cacheable + InventoryRowBuilder + Send + Sync + 'static,
    F: Future<Output = ClientResult<Prepared>> + Send + 'static,
>(
    source: &LiveSource,
    prepare: impl FnOnce(Requests) -> F,
) -> anyhow::Result<LiveTable>
where
    <T as TryFrom<vim_rs::types::structs::ObjectUpdate>>::Error: BoxableError,
{
    let cache = Arc::new(RwLock::new(ObjectCache::<T>::new()));
    let proxy = Box::new(ReadWriteCacheProxy::new(cache.clone()));
    let live = LiveView::open(source, proxy, prepare)?;
    let table = Box::new(IndexedCache::new(cache));
    Ok(LiveTable { table, live })
}

/// The objects that `property` of `object` refers to.
pub(crate) fn property_target(object: &ManagedObjectReference, property: &str) -> Target {
    Target::Objects(vec![ObjectSpec {
        obj: object.clone(),
        skip: Some(false),
        select_set: Some(vec![Box::new(TraversalSpec {
            selection_spec_: SelectionSpec {
                name: Some("expandProperty".to_string()),
            },
            r#type: object.r#type.as_str().to_string(),
            path: property.to_string(),
            skip: Some(false),
            select_set: None,
        })]),
    }])
}

//! vSphere tags of one object, for the summary pop-ups.
//!
//! Tags are only in the Automation API of vCenter. ESXi has none.

use crate::event::{AppEvent, Event};
use crate::login::Login;
use crate::operation_types::OperationId;
use anyhow::Result;
use futures::{StreamExt, TryStreamExt, stream};
use log::{debug, warn};
use ratatui::prelude::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use vc_auto::api::cis::tagging::{Category, Tag, TagAssociation};
use vc_auto::api::vapi::std::DynamicId;
use vc_auto::{Client, Error, Limits};
use vim_rs::types::structs::ManagedObjectReference;

/// For each request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Names rarely change, and each one costs a request.
const NAMES_LIFE: Duration = Duration::from_secs(300);
/// Requests for names at the same time.
const PARALLEL: usize = 8;

/// The tags of one category, both sorted by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagGroup {
    pub category: String,
    pub tags: Vec<String>,
}

/// What the tags section shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagsView {
    Loading,
    Ready(Vec<TagGroup>),
    /// The reason is in the log.
    Unavailable,
}

/// Names by ID that are forgotten after [`NAMES_LIFE`].
struct Names<T>(Mutex<HashMap<String, (Instant, T)>>);

impl<T: Clone> Names<T> {
    fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    fn get(&self, id: &str) -> Option<T> {
        let names = self.0.lock().unwrap();
        let (since, value) = names.get(id)?;
        (since.elapsed() < NAMES_LIFE).then(|| value.clone())
    }

    fn put(&self, id: &str, value: T) {
        let mut names = self.0.lock().unwrap();
        names.retain(|_, (since, _)| since.elapsed() < NAMES_LIFE);
        names.insert(id.into(), (Instant::now(), value));
    }
}

/// Loads tags in the background. Clones share what they know.
#[derive(Clone)]
pub struct TagLoader(Arc<Inner>);

struct Inner {
    login: Login,
    /// The tag's name and the ID of its category.
    tags: Names<(String, String)>,
    categories: Names<String>,
}

impl TagLoader {
    pub fn new(login: Login) -> Self {
        Self(Arc::new(Inner {
            login,
            tags: Names::new(),
            categories: Names::new(),
        }))
    }

    /// The result arrives as [`AppEvent::TagsLoaded`]. Any failure is only logged: the rest of the
    /// summary is useful without tags.
    pub fn load(
        &self,
        request_id: OperationId,
        object: &ManagedObjectReference,
        events: mpsc::UnboundedSender<Event>,
    ) {
        let this = self.clone();
        let object = DynamicId::new(object.r#type.as_str(), object.value.as_str());
        tokio::spawn(async move {
            let tags = match this.fetch(&object).await {
                Ok(groups) => TagsView::Ready(groups),
                Err(error) => {
                    warn!("Tags of {}: {error:#}", object.id);
                    TagsView::Unavailable
                }
            };
            let event = AppEvent::TagsLoaded { request_id, tags };
            let _ = events.send(Event::App(Box::new(event)));
        });
    }

    async fn fetch(&self, object: &DynamicId) -> Result<Vec<TagGroup>> {
        match self.fetch_once(object).await {
            // The session for tags can end on its own. The next one needs a new login.
            Err(error)
                if error
                    .downcast_ref::<Error>()
                    .is_some_and(Error::is_not_authenticated) =>
            {
                debug!("The session for tags is lost: {error:#}");
                self.fetch_once(object).await
            }
            result => result,
        }
    }

    async fn fetch_once(&self, object: &DynamicId) -> Result<Vec<TagGroup>> {
        let client = self.0.login.automation().await?;
        let mut limits = Limits::default();
        limits.timeout = Some(REQUEST_TIMEOUT);
        let client = client.with_limits(limits);
        let ids = TagAssociation::new(&client)
            .list_attached_tags(object)
            .await?;

        // Each step in parallel, and each category only once.
        let tags = for_each(ids, |id| self.tag(&client, id)).await?;
        let categories: BTreeSet<_> = tags
            .values()
            .map(|(_, category)| category.clone())
            .collect();
        let categories = for_each(categories, |id| self.category(&client, id)).await?;
        Ok(group(tags.into_values().map(|(tag, category)| {
            let category = categories.get(&category).cloned();
            (category.unwrap_or_else(|| "?".into()), tag)
        })))
    }

    async fn tag(&self, client: &Client, id: String) -> Result<Option<(String, String)>, Error> {
        if let Some(known) = self.0.tags.get(&id) {
            return Ok(Some(known));
        }
        let Some(tag) = readable(Tag::new(client).get(&id).await)? else {
            return Ok(None);
        };
        let tag = (tag.name, tag.category_id);
        self.0.tags.put(&id, tag.clone());
        Ok(Some(tag))
    }

    async fn category(&self, client: &Client, id: String) -> Result<Option<String>, Error> {
        if let Some(known) = self.0.categories.get(&id) {
            return Ok(Some(known));
        }
        let Some(category) = readable(Category::new(client).get(&id).await)? else {
            return Ok(None);
        };
        self.0.categories.put(&id, category.name.clone());
        Ok(Some(category.name))
    }
}

/// `None` if it was deleted in the meantime, or if the user may not read it.
fn readable<T>(result: Result<T, Error>) -> Result<Option<T>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if matches!(error.status(), Some(403 | 404)) => {
            debug!("Left out a tag or category: {error}");
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Runs `load` for all `ids`, and returns what it found.
async fn for_each<K, V, F>(
    ids: impl IntoIterator<Item = K>,
    load: impl Fn(K) -> F,
) -> Result<HashMap<K, V>, Error>
where
    K: Clone + Eq + Hash,
    F: Future<Output = Result<Option<V>, Error>>,
{
    // All futures first: a closure in the stream would make the task's future not `Send`.
    let loads: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let load = load(id.clone());
            async move { Ok::<_, Error>(load.await?.map(|value| (id, value))) }
        })
        .collect();
    stream::iter(loads)
        .buffer_unordered(PARALLEL)
        .try_filter_map(|found| async move { Ok(found) })
        .try_collect()
        .await
}

fn group(tags: impl Iterator<Item = (String, String)>) -> Vec<TagGroup> {
    // Sorted without regard to case, but names that differ only in case stay apart.
    let mut groups: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for (category, tag) in tags {
        let group = groups.entry((category.to_lowercase(), category));
        group.or_default().insert((tag.to_lowercase(), tag));
    }
    groups
        .into_iter()
        .map(|((_, category), tags)| TagGroup {
            category,
            tags: tags.into_iter().map(|(_, tag)| tag).collect(),
        })
        .collect()
}

const TITLE: Style = Style::new().fg(Color::Gray).add_modifier(Modifier::BOLD);
/// Yellow on dark umber.
const CATEGORY: Style = Style::new().fg(Color::Yellow).bg(Color::Rgb(92, 62, 24));
const TAG: Style = Style::new().fg(Color::Yellow);
const NOTE: Style = Style::new().fg(Color::Gray);
/// Between two categories on a line.
const GAP: usize = 3;

/// The section with its title, no line wider than `width`.
pub fn section(view: &TagsView, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(""), Line::styled("Tags", TITLE)];
    match view {
        TagsView::Loading => lines.push(Line::styled("loading…", NOTE)),
        TagsView::Unavailable => lines.push(Line::styled("(not available)", NOTE)),
        TagsView::Ready(groups) if groups.is_empty() => lines.push(Line::from("(no tags)")),
        TagsView::Ready(groups) => lines.extend(wrap(groups, width.max(8))),
    }
    lines
}

/// As many categories on a line as fit. One that is longer than a line goes on below.
fn wrap(groups: &[TagGroup], width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::default()];
    for group in groups {
        let badge = clip(&group.category, width / 2);
        let badge = Span::styled(format!(" {badge} "), CATEGORY);
        let last = group.tags.len().saturating_sub(1);
        let tags: Vec<_> = group
            .tags
            .iter()
            .enumerate()
            .map(|(i, tag)| {
                let tag = clip(tag, width - 3);
                let comma = if i < last { "," } else { "" };
                Span::styled(format!(" {tag}{comma}"), TAG)
            })
            .collect();

        let used = lines.last().map_or(0, Line::width);
        let all = badge.width() + tags.iter().map(Span::width).sum::<usize>();
        if used > 0 && used + GAP + all > width {
            lines.push(Line::default());
        } else if used > 0 {
            push(&mut lines, Span::raw(" ".repeat(GAP)));
        }
        push(&mut lines, badge);
        for tag in tags {
            if lines.last().map_or(0, Line::width) + tag.width() > width {
                lines.push(Line::default());
            }
            push(&mut lines, tag);
        }
    }
    lines
}

fn push(lines: &mut [Line<'static>], span: Span<'static>) {
    if let Some(line) = lines.last_mut() {
        line.push_span(span);
    }
}

/// By the width on the screen, not by characters.
fn clip(text: &str, width: usize) -> String {
    // Control characters would shift the rest of the line.
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    if Span::raw(text.as_str()).width() <= width {
        return text;
    }
    let mut clipped = String::new();
    for c in text.chars() {
        clipped.push(c);
        if Span::raw(clipped.as_str()).width() >= width {
            clipped.pop();
            break;
        }
    }
    clipped.push('…');
    clipped
}

#[cfg(test)]
mod tests;

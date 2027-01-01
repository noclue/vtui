use crate::event::{AppEvent, EventHandler};
use crate::live::{Applied, LiveSource, LiveView, Target};
use crate::prop_browser::browser::{BrowserMetadata, PropertyBrowser, PropertyBrowserState};
use crossterm::event::{KeyCode, KeyEvent};
use log::debug;
use miniserde::json::Object;
use ratatui::Frame;
use ratatui::layout::Rect;
use std::ops::DerefMut;
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tui_tree_widget::TreeState;
use vim_rs::core::error::Result as HubResult;
use vim_rs::core::pc_cache::ReadWriteCacheProxy;
use vim_rs::types::structs::{ManagedObjectReference, ObjectSpec};

pub struct PropertyBrowserManager {
    source: LiveSource,
    live: LiveView,
    browser_state: Arc<RwLock<PropertyBrowserState>>,
    obj: ManagedObjectReference,
}

#[derive(Debug)]
pub enum PropertyHistoryRecord {
    Managed {
        obj: ManagedObjectReference,
        state: TreeState<String>,
    },
    Static {
        metadata: BrowserMetadata,
        root: Object,
        state: TreeState<String>,
    },
}

pub struct StaticPropertyBrowserManager {
    browser_state: Arc<RwLock<PropertyBrowserState>>,
}

impl StaticPropertyBrowserManager {
    pub fn new(metadata: BrowserMetadata, root: Object) -> anyhow::Result<Self> {
        let browser_state = Arc::new(RwLock::new(PropertyBrowserState::from_static_json(
            metadata, root, None,
        )?));
        Ok(Self { browser_state })
    }

    pub fn from_history(
        metadata: BrowserMetadata,
        root: Object,
        state: TreeState<String>,
    ) -> anyhow::Result<Self> {
        let browser_state = Arc::new(RwLock::new(PropertyBrowserState::from_static_json(
            metadata,
            root,
            Some(state),
        )?));
        Ok(Self { browser_state })
    }

    pub fn load_history_record(
        &mut self,
        metadata: BrowserMetadata,
        root: Object,
        state: TreeState<String>,
    ) -> anyhow::Result<()> {
        let _ = self
            .browser_state
            .write()
            .expect("PropertyBrowserState lock poisoned")
            .load_json_root(metadata, None, root, Some(state));
        Ok(())
    }

    pub fn save_state(&mut self, events: &mut EventHandler) {
        let mut g = self
            .browser_state
            .write()
            .expect("PropertyBrowserState lock poisoned");
        let tree_state = g.replace_tree_state(None);
        let (metadata, root) = g.static_history_snapshot();
        events.send(AppEvent::PropertyManagerHistory(
            PropertyHistoryRecord::Static {
                metadata,
                root,
                state: tree_state,
            },
        ));
    }

    pub fn render(&mut self, frame: &mut Frame, body_area: Rect) {
        let props = PropertyBrowser::new();
        let mut state = self
            .browser_state
            .write()
            .expect("PropertyBrowserState lock poisoned");
        frame.render_stateful_widget(props, body_area, state.deref_mut());
    }

    pub fn handle_key(
        &mut self,
        key: &KeyEvent,
        events: &mut EventHandler,
    ) -> anyhow::Result<bool> {
        match key.code {
            KeyCode::Char('w') | KeyCode::Up => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .up();
            }
            KeyCode::Char('s') | KeyCode::Down => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .down();
            }
            KeyCode::Char('a') | KeyCode::Left => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .left();
            }
            KeyCode::Char('d') | KeyCode::Right => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .right();
            }
            KeyCode::Enter => {
                let selected = self
                    .browser_state
                    .read()
                    .expect("PropertyBrowserState lock poisoned")
                    .get_selected_object();
                let Some(selected) = selected else {
                    return Ok(false);
                };
                self.save_state(events);
                events.send(AppEvent::LoadProperties(selected));
            }
            KeyCode::Char('j') => {
                self.browser_state
                    .read()
                    .expect("PropertyBrowserState lock poisoned")
                    .dump_to_json()?;
            }
            _ => {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn get_hints(&self) -> (&'static [&'static str], &'static [&'static str]) {
        (
            &[],
            &[
                "q quit",
                "r resource",
                "j dump json",
                "Enter open",
                "z header",
            ],
        )
    }
}

impl PropertyBrowserManager {
    /// Opens an empty view. The properties arrive in the background.
    pub fn new(
        source: LiveSource,
        obj: ManagedObjectReference,
        tree_state: Option<TreeState<String>>,
    ) -> anyhow::Result<Self> {
        debug!(
            "PropertyBrowserManager::new creating live browser for {}:{}",
            obj.r#type.as_str(),
            obj.value
        );
        let state = PropertyBrowserState::new(obj.clone(), tree_state);
        let browser_state = Arc::new(RwLock::new(state));
        let target = Target::Objects(vec![ObjectSpec {
            obj: obj.clone(),
            skip: Some(false),
            select_set: None,
        }]);
        let cache = Box::new(ReadWriteCacheProxy::new(browser_state.clone()));
        let live = LiveView::open(&source, cache, |_| std::future::ready(Ok(target.into())))?;
        Ok(Self {
            source,
            live,
            browser_state,
            obj,
        })
    }

    /// Takes over what the hub has sent.
    pub fn apply(&mut self, deadline: Instant) -> HubResult<Applied> {
        self.live.apply(deadline)
    }

    pub fn live(&mut self) -> &mut LiveView {
        &mut self.live
    }

    /// The object, and the position in its tree. The tree is back at its start afterwards.
    pub fn take_position(&mut self) -> (ManagedObjectReference, TreeState<String>) {
        let tree_state = self
            .browser_state
            .write()
            .expect("PropertyBrowserState lock poisoned")
            .replace_tree_state(None);
        (self.obj.clone(), tree_state)
    }

    pub fn save_state(&mut self, events: &mut EventHandler) {
        let (obj, state) = self.take_position();
        let entry = PropertyHistoryRecord::Managed { obj, state };
        events.send(AppEvent::PropertyManagerHistory(entry));
    }

    pub fn render(&mut self, frame: &mut Frame, body_area: Rect) {
        let props = PropertyBrowser::new();
        let mut state = self
            .browser_state
            .write()
            .expect("PropertyBrowserState lock poisoned");
        frame.render_stateful_widget(props, body_area, state.deref_mut());
    }

    pub fn handle_key(
        &mut self,
        key: &KeyEvent,
        events: &mut EventHandler,
    ) -> anyhow::Result<bool> {
        match key.code {
            KeyCode::Char('w') | KeyCode::Up => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .up();
            }
            KeyCode::Char('s') | KeyCode::Down => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .down();
            }
            KeyCode::Char('a') | KeyCode::Left => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .left();
            }
            KeyCode::Char('d') | KeyCode::Right => {
                self.browser_state
                    .write()
                    .expect("PropertyBrowserState lock poisoned")
                    .right();
            }
            KeyCode::Enter => {
                self.enter(events)?;
            }
            KeyCode::Char('j') => {
                self.browser_state
                    .read()
                    .expect("PropertyBrowserState lock poisoned")
                    .dump_to_json()?;
            }
            _ => {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn get_hints(&self) -> (&'static [&'static str], &'static [&'static str]) {
        (
            &[],
            &[
                "q quit",
                "r resource",
                "j dump json",
                "Enter open",
                "z header",
            ],
        )
    }

    fn enter(&mut self, events: &mut EventHandler) -> anyhow::Result<()> {
        let selected = self
            .browser_state
            .read()
            .expect("PropertyBrowserState lock poisoned")
            .get_selected_object();
        if let Some(selected) = selected
            && selected.value != self.obj.value
        {
            let next = Self::new(self.source.clone(), selected, None)?;
            self.save_state(events);
            *self = next;
        }
        Ok(())
    }
}

#[cfg(test)]
mod hint_tests {
    #[test]
    fn both_property_browsers_keep_open_hints_and_add_header() {
        let source = include_str!("prop_mgr.rs");
        let implementation = source.split("mod hint_tests").next().unwrap_or(source);
        for line in [
            "q quit",
            "r resource",
            "j dump json",
            "Enter open",
            "z header",
        ] {
            assert_eq!(
                implementation.matches(line).count(),
                2,
                "{line} should appear in both property browsers"
            );
        }
    }
}

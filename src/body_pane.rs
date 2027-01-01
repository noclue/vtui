use crate::event::EventHandler;
use crate::live::{Applied, LiveView};
use crate::perf_overview::PerfOverview;
use crate::prop_browser::{PropertyBrowserManager, StaticPropertyBrowserManager};
use crate::resource_browser::ResourceManager;
use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;
use std::time::Instant;
use vim_rs::core::error::Result as HubResult;

// Variant names intentionally end with `Browser` to match the widget role in the UI.
#[allow(clippy::enum_variant_names)]
pub(crate) enum BodyPane {
    ResourceBrowser(Box<ResourceManager>),
    PropertyBrowser(PropertyBrowserManager),
    StaticPropertyBrowser(StaticPropertyBrowserManager),
    PerfOverview(PerfOverview),
}

/// What the app should do after a pane consumes a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneAction {
    Back,
}

/// Unified key handling result for [`BodyPane::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BodyKeyResult {
    pub handled: bool,
    pub new_perf_view: bool,
    pub action: Option<PaneAction>,
}

impl BodyPane {
    /// `None` for panes without live inventory data.
    pub fn live(&mut self) -> Option<&mut LiveView> {
        match self {
            BodyPane::ResourceBrowser(resource_manager) => Some(resource_manager.live()),
            BodyPane::PropertyBrowser(property_browser) => Some(property_browser.live()),
            BodyPane::StaticPropertyBrowser(_) | BodyPane::PerfOverview(_) => None,
        }
    }

    /// Takes over what the hub has sent.
    pub fn apply(&mut self, deadline: Instant) -> HubResult<Applied> {
        match self {
            BodyPane::ResourceBrowser(resource_manager) => resource_manager.apply(deadline),
            BodyPane::PropertyBrowser(property_browser) => property_browser.apply(deadline),
            BodyPane::StaticPropertyBrowser(_) | BodyPane::PerfOverview(_) => {
                Ok(Applied::default())
            }
        }
    }

    pub fn render(&mut self, frame: &mut Frame, body_area: Rect) {
        match self {
            BodyPane::ResourceBrowser(resource_manager) => {
                resource_manager.render(frame, body_area);
            }
            BodyPane::PropertyBrowser(property_browser) => {
                property_browser.render(frame, body_area);
            }
            BodyPane::StaticPropertyBrowser(static_browser) => {
                static_browser.render(frame, body_area);
            }
            BodyPane::PerfOverview(overview) => {
                overview.render(frame, body_area);
            }
        }
    }

    pub fn handle_key(
        &mut self,
        key: &KeyEvent,
        events: &mut EventHandler,
    ) -> anyhow::Result<BodyKeyResult> {
        match self {
            BodyPane::ResourceBrowser(resource_manager) => {
                let r = resource_manager.handle_key(key, events)?;
                Ok(BodyKeyResult {
                    handled: r.handled,
                    new_perf_view: r.new_perf_view,
                    action: None,
                })
            }
            BodyPane::PropertyBrowser(property_browser) => {
                let handled = property_browser.handle_key(key, events)?;
                Ok(BodyKeyResult {
                    handled,
                    new_perf_view: false,
                    action: None,
                })
            }
            BodyPane::StaticPropertyBrowser(static_browser) => {
                let handled = static_browser.handle_key(key, events)?;
                Ok(BodyKeyResult {
                    handled,
                    new_perf_view: false,
                    action: None,
                })
            }
            BodyPane::PerfOverview(overview) => Ok(overview.handle_key(key)),
        }
    }
    pub fn get_hints(&self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            BodyPane::ResourceBrowser(resource_manager) => resource_manager.get_hints(),
            BodyPane::PropertyBrowser(property_browser) => property_browser.get_hints(),
            BodyPane::StaticPropertyBrowser(static_browser) => static_browser.get_hints(),
            BodyPane::PerfOverview(_) => crate::perf_overview::hints(),
        }
    }
}

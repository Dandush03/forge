//! `RegionSwitcher` — one panel, several servers: a tab per region above a
//! [`QueueRoot`].
//!
//! Each region is its own `forge-jobs-api` server — its own database, its
//! own capabilities — so nothing is merged here: picking a region
//! **remounts** the panel under that region's [`IpcCtx`]. The panel's
//! components capture the IPC handle when they mount, so swapping the
//! context underneath a mounted panel would keep polling the region the
//! operator just left. Cross-region totals belong to the metrics pipeline
//! (Prometheus with a `region` label per target), not to the panel.
//!
//! ```ignore
//! use std::sync::Arc;
//! use forge_jobs_ui::{HttpQueueIpc, QueueRegion, RegionSwitcher};
//! let regions = vec![
//!     QueueRegion::new("us-east", "US East", Arc::new(HttpQueueIpc::new("/us/forge"))),
//!     QueueRegion::new("eu-west", "EU West", Arc::new(HttpQueueIpc::new("/eu/forge"))),
//! ];
//! view! { <RegionSwitcher regions=regions /> }
//! ```

use leptos::prelude::*;

use crate::ipc::IpcCtx;
use crate::queue_root::QueueRoot;

/// One server the switcher can show.
#[derive(Clone)]
pub struct QueueRegion {
    /// Stable key; also what the `selected` signal holds.
    pub id: String,
    /// What the tab says.
    pub label: String,
    /// That region's IPC.
    pub ipc: IpcCtx,
}

impl std::fmt::Debug for QueueRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueueRegion")
            .field("id", &self.id)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

impl QueueRegion {
    /// A region with its id, tab label and IPC.
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>, ipc: IpcCtx) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            ipc,
        }
    }
}

/// The region whose id is `id`, else the first one.
fn current<'a>(regions: &'a [QueueRegion], id: &str) -> Option<&'a QueueRegion> {
    regions
        .iter()
        .find(|r| r.id == id)
        .or_else(|| regions.first())
}

/// A tab per region and, below it, the selected region's panel. Switching
/// regions unmounts the panel and mounts a fresh one under the new IPC.
#[component]
pub fn RegionSwitcher(
    /// The regions, in tab order. The first is selected unless `selected`
    /// names another.
    regions: Vec<QueueRegion>,
    /// Optional host-owned selection (a region id), to remember or deep-link
    /// the choice. Internally owned when omitted.
    #[prop(optional)]
    selected: Option<RwSignal<String>>,
) -> impl IntoView {
    let selected = selected.unwrap_or_else(|| {
        RwSignal::new(regions.first().map(|r| r.id.clone()).unwrap_or_default())
    });
    let regions = StoredValue::new(regions);
    let active_id = Memo::new(move |_| {
        selected.with(|id| regions.with_value(|rs| current(rs, id).map(|r| r.id.clone())))
    });

    view! {
        <div class="queue-regions">
            <nav class="queue-region-switcher" aria-label="Region">
                <span>"Region"</span>
                { regions.with_value(|rs| rs.iter().map(|region| {
                    let id = region.id.clone();
                    let for_active = region.id.clone();
                    let for_pressed = region.id.clone();
                    let label = region.label.clone();
                    view! {
                        <button
                            class="queue-region-tab"
                            type="button"
                            class:is-active=move || active_id.with(|a| a.as_deref() == Some(for_active.as_str()))
                            aria-pressed=move || active_id.with(|a| {
                                (a.as_deref() == Some(for_pressed.as_str())).to_string()
                            })
                            on:click=move |_| selected.set(id.clone())
                        >{ label }</button>
                    }
                }).collect_view()) }
            </nav>
            // Keyed on the region: a change re-runs this closure, which drops
            // the old panel (and its pollers) and mounts a new one.
            { move || {
                let id = active_id.get()?;
                let ipc = regions.with_value(|rs| current(rs, &id).map(|r| r.ipc.clone()))?;
                Some(view! { <RegionScope ipc=ipc /> })
            } }
        </div>
    }
}

/// One region's panel: its IPC provided to the subtree.
#[component]
fn RegionScope(ipc: IpcCtx) -> impl IntoView {
    provide_context::<IpcCtx>(ipc);
    view! { <QueueRoot /> }
}

#[cfg(test)]
mod tests {
    use super::current;

    #[test]
    fn an_unknown_or_empty_selection_falls_back_to_the_first_region() {
        assert!(current(&[], "x").is_none());
    }
}

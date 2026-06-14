//! Generic expandable chart card: a titled `.queue-metrics-card` with an
//! expand button that pops the chart open in a viewport-sized modal.
//!
//! Chart-content agnostic — the caller passes a `render(height)` closure
//! that builds the chart (any `AreaChart`) at the given plot height. It's
//! called once for the inline (compact) chart and again, taller, inside
//! the modal, so every panel gets the same expand affordance without the
//! wrapper knowing the chart's data type.
//!
//! Rendered inline (not portaled to `<body>`) so the modal keeps the
//! host's theme CSS variables (`--bg-elev`/`--border` are scoped to the
//! panel container); the high z-index in `panel.css` is what clears the
//! host app shell's nav.

use leptos::prelude::*;

/// Inline (in-card) plot height in px — the cards are a scan view.
pub const CHART_HEIGHT_COMPACT: u32 = 180;
/// Fallback modal plot height if the viewport size can't be read.
const CHART_HEIGHT_MODAL_FALLBACK: u32 = 520;
/// Fraction of the viewport height the modal plot fills — the rest leaves
/// room for the modal's header/padding within ~90vh.
const MODAL_HEIGHT_VH: f64 = 0.78;

/// The modal plot height in px, derived from the current viewport height
/// (the `AreaChart` height prop is px, not a CSS unit, and feeds the SVG
/// layout math — so a `vh` has to be resolved to px here). Computed when
/// the modal opens; falls back to a fixed height off-DOM.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "viewport height is a small positive pixel count; truncating to u32 for the chart layout is exact enough"
)]
fn modal_chart_height_px() -> u32 {
    leptos::web_sys::window()
        .and_then(|w| w.inner_height().ok())
        .and_then(|v| v.as_f64())
        .map(|h| (h * MODAL_HEIGHT_VH) as u32)
        .filter(|&h| h > 0)
        .unwrap_or(CHART_HEIGHT_MODAL_FALLBACK)
}

/// A titled chart with an expand-to-modal button. Renders a label row
/// (label + ⤢), the inline chart, and — when expanded — a viewport-sized
/// modal copy. **Does not** impose an outer card, so it drops into either
/// a `.queue-metrics-card` (one card per chart) or a per-queue mini-chart
/// `<div>` (several charts per card). `render(height)` builds the chart at
/// the given plot height — called inline (compact) and again in the modal.
/// Closes on the × or a scrim (click-outside) click.
#[component]
pub fn ExpandableChart<F, V>(
    /// Chart / modal title.
    label: &'static str,
    /// Builds the chart at a given plot height (px). Called for the inline
    /// chart and again, taller, in the modal.
    render: F,
) -> impl IntoView
where
    F: Fn(u32) -> V + Send + Sync + 'static,
    V: IntoView + 'static,
{
    let open = RwSignal::new(false);
    let inline = render(CHART_HEIGHT_COMPACT);
    let modal = move || {
        open.get().then(|| {
            view! {
                <div class="queue-chart-scrim" on:click=move |_| open.set(false)></div>
                <div class="queue-chart-modal" role="dialog" aria-modal="true">
                    <div class="queue-chart-modal-head">
                        <div class="queue-metrics-label">{ label }</div>
                        <button
                            class="queue-chart-modal-close"
                            type="button"
                            title="Close"
                            on:click=move |_| open.set(false)
                        >"×"</button>
                    </div>
                    { render(modal_chart_height_px()) }
                </div>
            }
        })
    };

    view! {
        <div class="queue-chart-headrow">
            <div class="queue-metrics-label">{ label }</div>
            <button
                class="queue-chart-expand"
                type="button"
                title="Open chart in a larger view"
                on:click=move |_| open.set(true)
            >"⤢"</button>
        </div>
        { inline }
        { modal }
    }
}

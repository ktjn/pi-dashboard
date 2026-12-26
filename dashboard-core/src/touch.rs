use std::collections::BTreeMap;
use time::{Duration, OffsetDateTime};

pub const REFETCH_RATE_LIMIT_SECONDS: u32 = 30;
/// Longest pause between two taps of one multi-tap.
pub const MULTI_TAP_WINDOW: Duration = Duration::milliseconds(500);
/// How far (logical px) a later tap may land from the first and still belong
/// to the same multi-tap. Less than the distance between two idea rows.
pub const MULTI_TAP_RADIUS_PX: f32 = 90.0;
/// Taps on an idea that replace it with another one.
pub const REPLACE_IDEA_TAPS: u32 = 3;

/// `[touch]` in `board.toml`. `enabled = false` (or the table absent, see
/// `board_config.rs`) disables all touch handling per `req-touch-resilience`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchConfig {
    pub enabled: bool,
    pub wake_seconds: u32,
    pub idle_timeout_seconds: u32,
}

impl TouchConfig {
    pub const DEFAULT_WAKE_SECONDS: u32 = 120;
    pub const DEFAULT_IDLE_TIMEOUT_SECONDS: u32 = 45;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchMode {
    Default,
    Wake,
}

/// Quick successive taps on one idea. Taps are matched by where the first one
/// landed, not by what is under them now: that first tap opens or closes the
/// row, which can move another row or the "next panel" area under the finger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdeaTaps {
    pub title: String,
    pub count: u32,
    /// Logical pixels, rounded.
    pub first_at: (i32, i32),
    pub last_tap_at: OffsetDateTime,
}

impl IdeaTaps {
    fn is_open(&self, now: OffsetDateTime) -> bool {
        (Duration::ZERO..=MULTI_TAP_WINDOW).contains(&(now - self.last_tap_at))
    }

    fn continues_at(&self, (x, y): (f32, f32), now: OffsetDateTime) -> bool {
        let (dx, dy) = (x - self.first_at.0 as f32, y - self.first_at.1 as f32);
        self.is_open(now) && dx.hypot(dy) <= MULTI_TAP_RADIUS_PX
    }
}

/// `spec.yaml`'s `touch-state` data model. `last_input_at` is a single,
/// global "most recent touch of any kind" timestamp rather than one per
/// field - `revert_idle` uses it to expire `football_index` and
/// `expanded_departure` together, matching the one-field shape the spec
/// actually defines instead of inventing a per-widget timer each.
/// `wake_until` is an absolute
/// expiry set once at entry, never slid forward by later taps - see
/// `touch_never_extends_wake_past_configured_duration`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TouchState {
    pub mode: TouchMode,
    pub wake_until: Option<OffsetDateTime>,
    pub football_index: Option<usize>,
    pub expanded_departure: Option<String>,
    /// Title of the idea whose details are shown in the ideas panel.
    pub expanded_idea: Option<String>,
    pub idea_taps: Option<IdeaTaps>,
    pub last_input_at: Option<OffsetDateTime>,
    pub last_refetch_at: BTreeMap<String, OffsetDateTime>,
}

impl TouchState {
    pub fn new() -> Self {
        Self {
            mode: TouchMode::Default,
            wake_until: None,
            football_index: None,
            expanded_departure: None,
            expanded_idea: None,
            idea_taps: None,
            last_input_at: None,
            last_refetch_at: BTreeMap::new(),
        }
    }

    /// Whether another tap at `now` could still belong to a multi-tap, so the
    /// caller can poll input often enough not to merge two taps into one.
    pub fn awaits_multi_tap(&self, now: OffsetDateTime) -> bool {
        self.idea_taps
            .as_ref()
            .is_some_and(|taps| taps.is_open(now))
    }
}

impl Default for TouchState {
    fn default() -> Self {
        Self::new()
    }
}

/// What the screen was showing when the touch landed, decided by the caller
/// from the already-resolved schedule/override state - `touch.rs`
/// has no access to and no need for that state itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayContext {
    Blanked,
    Dashboard,
}

/// What was tapped, only meaningful in `DisplayContext::Dashboard` - a tap
/// while `Blanked` wakes regardless of
/// target, since nothing panel-specific is visible to tap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TouchTarget {
    Header,
    FootballPanel {
        panel_count: usize,
        current_index: usize,
    },
    DepartureRow {
        departure_id: String,
    },
    /// One pick in the ideas panel. Expanding it also selects that
    /// panel, so both last until the same idle timeout.
    IdeaRow {
        title: String,
        panel_count: usize,
        current_index: usize,
    },
    StalePanel {
        provider: String,
    },
}

/// A side effect for the caller (`dashboard-pi`) to carry out. `touch.rs`
/// itself does no I/O - see `req-touch-security`: touch can only drive view
/// state and these bounded, temporary requests, never configuration,
/// credentials or permanent power state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TouchEffect {
    WakeDisplay,
    RefreshDeparturesRequested,
    RequestPanelRefetch {
        provider: String,
    },
    /// Show another idea instead of this one for the rest of the day.
    ReplaceIdea {
        title: String,
    },
}

/// Applies one touch event to `state`. Pure: takes every input it needs as a
/// plain value, including `now`, rather than reading a clock itself.
pub fn apply_touch(
    state: &TouchState,
    context: DisplayContext,
    target: TouchTarget,
    now: OffsetDateTime,
    config: &TouchConfig,
) -> (TouchState, Vec<TouchEffect>) {
    if !config.enabled {
        return (state.clone(), Vec::new());
    }

    match context {
        DisplayContext::Blanked => wake(state, now, config),
        DisplayContext::Dashboard => dashboard_tap(state, target, now),
    }
}

/// Applies one tap on the visible dashboard: `target` is what the current
/// layout has at `position` (logical pixels).
///
/// The first tap on an idea acts at once, like any other tap. Quick further
/// taps in the same place belong to it and do nothing until the third, which
/// replaces the idea; any beyond that are ignored until the taps pause.
pub fn apply_tap(
    state: &TouchState,
    target: Option<TouchTarget>,
    position: (f32, f32),
    now: OffsetDateTime,
    config: &TouchConfig,
) -> (TouchState, Vec<TouchEffect>) {
    if !config.enabled {
        return (state.clone(), Vec::new());
    }

    if let Some(taps) = &state.idea_taps
        && taps.continues_at(position, now)
    {
        let count = taps.count.saturating_add(1);
        let mut next = state.clone();
        next.idea_taps = Some(IdeaTaps {
            count,
            last_tap_at: now,
            ..taps.clone()
        });
        next.last_input_at = Some(now);
        if count != REPLACE_IDEA_TAPS {
            return (next, Vec::new());
        }
        next.expanded_idea = None;
        let title = taps.title.clone();
        return (next, vec![TouchEffect::ReplaceIdea { title }]);
    }

    let Some(target) = target else {
        return (state.clone(), Vec::new());
    };
    let idea_taps = match &target {
        TouchTarget::IdeaRow { title, .. } => Some(IdeaTaps {
            title: title.clone(),
            count: 1,
            first_at: (position.0.round() as i32, position.1.round() as i32),
            last_tap_at: now,
        }),
        _ => None,
    };
    let (mut next, effects) = apply_touch(state, DisplayContext::Dashboard, target, now, config);
    next.idea_taps = idea_taps;
    (next, effects)
}

fn wake(
    state: &TouchState,
    now: OffsetDateTime,
    config: &TouchConfig,
) -> (TouchState, Vec<TouchEffect>) {
    if state.mode == TouchMode::Wake && state.wake_until.is_some_and(|until| now < until) {
        return (state.clone(), Vec::new());
    }
    let mut next = state.clone();
    next.mode = TouchMode::Wake;
    next.wake_until = Some(now + Duration::seconds(i64::from(config.wake_seconds)));
    next.last_input_at = Some(now);
    // A wake tap starts the dashboard from its default view, not whatever
    // bottom panel or expanded departure happened to be
    // showing when the display last blanked: that interaction is stale by
    // the time anyone's looking at the screen again, and the data it
    // referenced (e.g. a specific departure_id) may no longer even exist.
    next.football_index = None;
    next.expanded_departure = None;
    next.expanded_idea = None;
    next.idea_taps = None;
    (
        next,
        vec![
            TouchEffect::WakeDisplay,
            TouchEffect::RefreshDeparturesRequested,
        ],
    )
}

fn dashboard_tap(
    state: &TouchState,
    target: TouchTarget,
    now: OffsetDateTime,
) -> (TouchState, Vec<TouchEffect>) {
    match target {
        TouchTarget::Header => (state.clone(), Vec::new()),
        TouchTarget::FootballPanel {
            panel_count,
            current_index,
        } => {
            if panel_count == 0 {
                return (state.clone(), Vec::new());
            }
            let mut next = state.clone();
            let base = state.football_index.unwrap_or(current_index % panel_count);
            next.football_index = Some((base + 1) % panel_count);
            next.last_input_at = Some(now);
            (next, Vec::new())
        }
        TouchTarget::DepartureRow { departure_id } => {
            let mut next = state.clone();
            next.expanded_departure =
                if state.expanded_departure.as_deref() == Some(departure_id.as_str()) {
                    None
                } else {
                    Some(departure_id)
                };
            next.last_input_at = Some(now);
            (next, Vec::new())
        }
        TouchTarget::IdeaRow {
            title,
            panel_count,
            current_index,
        } => {
            let mut next = state.clone();
            if state.expanded_idea.as_deref() == Some(title.as_str()) {
                next.expanded_idea = None;
            } else {
                next.expanded_idea = Some(title);
                if panel_count > 0 {
                    next.football_index = Some(current_index % panel_count);
                }
            }
            next.last_input_at = Some(now);
            (next, Vec::new())
        }
        TouchTarget::StalePanel { provider } => {
            let rate_limit = Duration::seconds(i64::from(REFETCH_RATE_LIMIT_SECONDS));
            let rate_limited = state
                .last_refetch_at
                .get(&provider)
                .is_some_and(|&last| now < last + rate_limit);
            if rate_limited {
                return (state.clone(), Vec::new());
            }
            let mut next = state.clone();
            next.last_refetch_at.insert(provider.clone(), now);
            next.last_input_at = Some(now);
            (next, vec![TouchEffect::RequestPanelRefetch { provider }])
        }
    }
}

/// Clears any touch-driven state whose timeout has passed, independent of
/// new input - the caller ticks this once a loop. This is where
/// `touch_state_reverts_after_idle_timeout` actually takes effect.
pub fn revert_idle(state: &TouchState, now: OffsetDateTime, config: &TouchConfig) -> TouchState {
    let mut next = state.clone();

    if next.mode == TouchMode::Wake && next.wake_until.is_some_and(|until| now >= until) {
        next.mode = TouchMode::Default;
        next.wake_until = None;
    }

    let idle_expired = next.last_input_at.is_some_and(|last_input_at| {
        now >= last_input_at + Duration::seconds(i64::from(config.idle_timeout_seconds))
    });
    if idle_expired {
        next.football_index = None;
        next.expanded_departure = None;
        next.expanded_idea = None;
        next.idea_taps = None;
        // Once idle has fully reverted the state it tracks, there's
        // nothing left for it to describe; leaving the old timestamp in
        // place would make the state look like input is still pending
        // review (e.g. to anything comparing TouchState for equality or
        // added later that checks `last_input_at.is_some()`), rather than
        // genuinely idle.
        next.last_input_at = None;
    }

    let rate_limit = Duration::seconds(i64::from(REFETCH_RATE_LIMIT_SECONDS));
    next.last_refetch_at
        .retain(|_, last| now < *last + rate_limit);

    next
}

/// Ends an active touch-wake window immediately, e.g. in response to a
/// manual remote-control "off" override: without this, `effective_display_
/// power` (`dashboard-pi/src/main.rs`) would keep the screen on until the
/// wake window's own timeout elapsed, silently overriding the operator's
/// explicit "off" for up to `wake_seconds`. A no-op outside `TouchMode::Wake`.
pub fn clear_wake(state: &TouchState) -> TouchState {
    let mut next = state.clone();
    if next.mode == TouchMode::Wake {
        next.mode = TouchMode::Default;
        next.wake_until = None;
    }
    next
}

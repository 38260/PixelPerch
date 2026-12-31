//! Pure decisions for the closed island's content and compact indicators.

use crate::config::UnreadDisplay;

/// The kinds of small indicator that may sit beside the closed clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClosedIndicatorKind {
    Notification,
    Calendar,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedIndicator {
    pub kind: ClosedIndicatorKind,
    /// Formatted unread count, absent for icon-only and calendar indicators.
    pub badge: Option<String>,
}

/// A notification's compact count, capped so it fits the closed island.
pub fn unread_badge(count: usize) -> Option<String> {
    match count {
        0 => None,
        n if n > 9 => Some("9+".into()),
        n => Some(n.to_string()),
    }
}

pub fn notification_indicator(count: usize, display: UnreadDisplay) -> Option<ClosedIndicator> {
    if count == 0 || display == UnreadDisplay::Off {
        return None;
    }
    let badge = match display {
        UnreadDisplay::IconCount => unread_badge(count),
        UnreadDisplay::Icon | UnreadDisplay::Off => None,
    };
    Some(ClosedIndicator { kind: ClosedIndicatorKind::Notification, badge })
}

pub fn calendar_indicator() -> ClosedIndicator {
    ClosedIndicator { kind: ClosedIndicatorKind::Calendar, badge: None }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct IndicatorPlan {
    pub notification: bool,
    pub badge: bool,
    pub calendar: bool,
}

impl IndicatorPlan {
    pub fn count(self) -> usize {
        usize::from(self.notification) + usize::from(self.calendar)
    }
}

/// The indicator choices in priority order. A notification keeps its badge
/// before the calendar is dropped, and keeps its icon before the count goes.
fn indicator_choices(
    notification: Option<(f32, f32)>,
    calendar: Option<f32>,
) -> Vec<IndicatorPlan> {
    let mut out = Vec::new();
    if let Some((icon, full)) = notification {
        let has_badge = full > icon + 0.01;
        if calendar.is_some() {
            out.push(IndicatorPlan { notification: true, badge: has_badge, calendar: true });
        }
        out.push(IndicatorPlan { notification: true, badge: has_badge, calendar: false });
        if has_badge {
            out.push(IndicatorPlan { notification: true, badge: false, calendar: false });
        }
    } else if calendar.is_some() {
        out.push(IndicatorPlan { notification: false, badge: false, calendar: true });
    }
    out.push(IndicatorPlan::default());
    out
}

fn indicator_total(choice: IndicatorPlan, notification: Option<(f32, f32)>, calendar: Option<f32>, gap: f32) -> f32 {
    let notif = if choice.notification {
        notification.map(|(icon, full)| if choice.badge { full } else { icon }).unwrap_or(0.0)
    } else {
        0.0
    };
    let cal = if choice.calendar { calendar.unwrap_or(0.0) } else { 0.0 };
    notif + cal + if choice.count() == 2 { gap } else { 0.0 }
}

/// Choose indicators that fit beside a live title, keeping notification
/// priority over the calendar and its own icon over its count.
pub fn indicator_plan(
    available: f32,
    notification: Option<(f32, f32)>,
    calendar: Option<f32>,
    gap: f32,
) -> IndicatorPlan {
    for choice in indicator_choices(notification, calendar) {
        let width = indicator_total(choice, notification, calendar, gap);
        if width <= available + 0.01 {
            return choice;
        }
    }
    IndicatorPlan::default()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdleWidths {
    pub width: f32,
    pub time: f32,
    pub date: f32,
    pub gap: f32,
    pub pad: f32,
    pub min_scale: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdlePlan {
    pub scale: f32,
    pub show_date: bool,
    pub indicators: IndicatorPlan,
}

fn fit_idle(w: IdleWidths, mark: f32) -> (f32, bool, bool) {
    let room = (w.width - 2.0 * w.pad).max(0.0);
    if w.date <= 0.0 {
        let scale = fit_scale(room, w.time + mark);
        return (scale, false, scale >= w.min_scale);
    }
    let all = w.time + w.gap + w.date + mark;
    if all <= room {
        return (1.0, true, true);
    }
    let scale = fit_scale(room, all);
    if scale >= w.min_scale {
        return (scale, true, true);
    }
    let scale = fit_scale(room, w.time + mark);
    (scale, false, scale >= w.min_scale)
}

fn fit_scale(room: f32, needed: f32) -> f32 {
    if !room.is_finite() || !needed.is_finite() || room <= 0.0 || needed <= 0.0 {
        return 0.0;
    }
    (room / needed).clamp(0.0, 1.0)
}

/// Fit the clock, optional date, and indicators without letting a secondary
/// prompt push the clock below its readable minimum.
pub fn plan_idle(
    widths: IdleWidths,
    notification: Option<(f32, f32)>,
    calendar: Option<f32>,
    indicator_gap: f32,
) -> IdlePlan {
    for choice in indicator_choices(notification, calendar) {
        let mark = indicator_total(choice, notification, calendar, indicator_gap);
        let (scale, show_date, fits_min) = fit_idle(widths, mark);
        if fits_min {
            return IdlePlan { scale, show_date, indicators: choice };
        }
    }
    let (scale, show_date, _) = fit_idle(widths, 0.0);
    let minimum = if widths.min_scale.is_finite() { widths.min_scale.clamp(0.0, 1.0) } else { 0.0 };
    IdlePlan { scale: scale.max(minimum), show_date, indicators: IndicatorPlan::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_counts_stop_at_nine_plus() {
        assert_eq!(unread_badge(0), None);
        assert_eq!(unread_badge(1).as_deref(), Some("1"));
        assert_eq!(unread_badge(9).as_deref(), Some("9"));
        assert_eq!(unread_badge(10).as_deref(), Some("9+"));
    }

    #[test]
    fn unread_display_modes_only_change_the_indicator() {
        let full = notification_indicator(3, UnreadDisplay::IconCount).unwrap();
        assert_eq!(full.kind, ClosedIndicatorKind::Notification);
        assert_eq!(full.badge.as_deref(), Some("3"));
        assert_eq!(notification_indicator(3, UnreadDisplay::Icon).unwrap().badge, None);
        assert_eq!(notification_indicator(3, UnreadDisplay::Off), None);
        assert_eq!(notification_indicator(0, UnreadDisplay::IconCount), None);
    }

    #[test]
    fn indicators_keep_notification_priority_and_drop_its_count_before_its_icon() {
        let plan = indicator_plan(60.0, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert_eq!(plan, IndicatorPlan { notification: true, badge: true, calendar: true });

        let plan = indicator_plan(30.0, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert_eq!(plan, IndicatorPlan { notification: true, badge: true, calendar: false });

        let plan = indicator_plan(28.0, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert_eq!(plan, IndicatorPlan { notification: true, badge: true, calendar: false });

        let plan = indicator_plan(12.0, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert_eq!(plan, IndicatorPlan { notification: true, badge: false, calendar: false });

        let plan = indicator_plan(4.0, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert_eq!(plan, IndicatorPlan::default());
    }

    #[test]
    fn the_clock_hides_the_date_before_dropping_an_unread_icon() {
        let widths = IdleWidths { width: 148.0, time: 70.0, date: 62.0, gap: 8.0, pad: 8.0, min_scale: 0.82 };
        let plan = plan_idle(widths, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert!(plan.indicators.notification);
        assert!(!plan.show_date, "the long date is secondary");
        assert!(plan.scale >= widths.min_scale);

        let narrow = IdleWidths { width: 140.0, time: 100.0, date: 60.0, gap: 8.0, pad: 8.0, min_scale: 0.82 };
        let plan = plan_idle(narrow, Some((12.0, 22.0)), Some(12.0), 4.0);
        assert!(plan.scale >= narrow.min_scale);
        assert!(!plan.show_date);
    }

    #[test]
    fn a_large_clock_keeps_the_count_when_the_combined_indicator_fits() {
        let widths = IdleWidths { width: 300.0, time: 100.0, date: 0.0, gap: 8.0, pad: 8.0, min_scale: 0.82 };
        let plan = plan_idle(widths, Some((18.0, 33.0)), None, 6.0);
        assert_eq!(plan.scale, 1.0);
        assert!(plan.indicators.notification);
        assert!(plan.indicators.badge, "the count stays beside its icon when there is room");
    }

    #[test]
    fn no_indicators_keeps_the_existing_clock_fit() {
        let widths = IdleWidths { width: 148.0, time: 70.0, date: 62.0, gap: 8.0, pad: 8.0, min_scale: 0.82 };
        let plan = plan_idle(widths, None, None, 4.0);
        assert_eq!(plan.indicators, IndicatorPlan::default());
        assert!(plan.show_date);
        assert!(plan.scale >= widths.min_scale);
    }

    #[test]
    fn an_impossibly_narrow_area_never_produces_a_negative_scale() {
        let widths = IdleWidths { width: 10.5, time: 60.0, date: 0.0, gap: 8.0, pad: 8.0, min_scale: 0.82 };
        let plan = plan_idle(widths, Some((18.0, 33.0)), Some(18.0), 6.0);
        assert!(plan.scale.is_finite());
        assert!(plan.scale >= widths.min_scale);
        assert_eq!(plan.indicators, IndicatorPlan::default());
    }
}

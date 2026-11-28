//! Pure policy selecting upcoming HIGH-impact desktop notifications with cross-source dedup.

use std::collections::HashSet;

use jiff::Timestamp;

use crate::core::event_matching::{EventIdentity, event_identity, events_probably_duplicate};
use crate::core::models::{CalendarEvent, ImpactLevel};
use crate::core::timezones::try_parse_utc;

#[derive(Debug, Default)]
pub struct NotificationPolicy {
    notified_keys: HashSet<EventIdentity>,
    notified_events: Vec<CalendarEvent>,
}

#[derive(Debug, Clone)]
pub struct DueNotification {
    pub event: CalendarEvent,
    pub event_ts: Timestamp,
    pub remaining_minutes: i64,
}

impl NotificationPolicy {
    pub fn due_events(
        &mut self,
        events: &[CalendarEvent],
        lead_minutes: u32,
        now: Option<Timestamp>,
        commit: bool,
    ) -> Vec<DueNotification> {
        if lead_minutes == 0 {
            return Vec::new();
        }
        let current = now.unwrap_or_else(Timestamp::now);

        self.notified_events
            .retain(|ev| try_parse_utc(&ev.utc_dt).is_some_and(|ts| ts >= current));
        self.notified_keys = self.notified_events.iter().map(event_identity).collect();

        let mut selected = self.notified_events.clone();
        let lead_secs = (lead_minutes as f64) * 60.0;

        let mut candidates: Vec<(&CalendarEvent, Timestamp)> = Vec::new();
        for ev in events {
            if ev.impact != ImpactLevel::High {
                continue;
            }
            let Some(ts) = try_parse_utc(&ev.utc_dt) else {
                continue;
            };
            let rem = (ts.as_second() - current.as_second()) as f64
                + (ts.subsec_nanosecond() - current.subsec_nanosecond()) as f64 * 1e-9;
            if rem > 0.0 && rem <= lead_secs {
                candidates.push((ev, ts));
            }
        }

        candidates.sort_by_key(|(_, ts)| *ts);

        let mut due = Vec::new();
        for (ev, ts) in candidates {
            let key = event_identity(ev);
            if self.notified_keys.contains(&key) {
                continue;
            }
            if selected
                .iter()
                .any(|prev| events_probably_duplicate(ev, prev))
            {
                continue;
            }
            selected.push(ev.clone());
            if commit {
                self.mark_delivered(ev.clone());
            }
            let rem_secs = (ts.as_second() - current.as_second()) as f64
                + (ts.subsec_nanosecond() - current.subsec_nanosecond()) as f64 * 1e-9;
            let remaining_minutes = (rem_secs / 60.0).ceil().max(1.0) as i64;
            due.push(DueNotification {
                event: ev.clone(),
                event_ts: ts,
                remaining_minutes,
            });
        }
        due
    }

    pub fn mark_delivered(&mut self, event: CalendarEvent) {
        self.notified_keys.insert(event_identity(&event));
        self.notified_events.push(event);
    }
}

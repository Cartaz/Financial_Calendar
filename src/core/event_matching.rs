//! Canonical cross-source duplicate matching (Union-Find, 15-min UTC window,
//! NFKD normalization + substring >= 8 + multiset bigram Dice >= 0.72).

use std::collections::HashMap;

use jiff::{SignedDuration, Timestamp};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::canonical_combining_class;

use crate::core::models::{CalendarEvent, CalendarSource};
use crate::core::timezones::try_parse_utc;

const DUPLICATE_WINDOW: SignedDuration = SignedDuration::from_secs(15 * 60);
const DUPLICATE_DICE_THRESHOLD: f64 = 0.72;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventIdentity {
    pub source: CalendarSource,
    pub utc_dt: String,
    pub country: String,
    pub event_name: String,
}

pub fn event_identity(event: &CalendarEvent) -> EventIdentity {
    EventIdentity {
        source: event.source,
        utc_dt: event.utc_dt.clone(),
        country: event.country.clone(),
        event_name: event.event_name.clone(),
    }
}

/// Unicode casefolding helper matching Python's `str.casefold()` for Latin/Greek/German/Turkish edge cases.
pub fn casefold_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\u{00DF}' | '\u{1E9E}' => out.push_str("ss"), // ß / ẞ
            '\u{03C2}' => out.push('\u{03C3}'),            // final sigma ς -> σ
            '\u{0130}' => out.push_str("i\u{0307}"),       // İ
            '\u{FB00}' => out.push_str("ff"),
            '\u{FB01}' => out.push_str("fi"),
            '\u{FB02}' => out.push_str("fl"),
            '\u{FB03}' => out.push_str("ffi"),
            '\u{FB04}' => out.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

pub fn normalized_name(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_was_space = true;
    for ch in value.nfkd() {
        if canonical_combining_class(ch) != 0 {
            continue;
        }
        let folded = casefold_str(&ch.to_string());
        for fc in folded.chars() {
            if fc.is_ascii_alphanumeric() {
                out.push(fc);
                last_was_space = false;
            } else if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn bigram_dice(left: &str, right: &str) -> f64 {
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    if left == right {
        return 1.0;
    }
    let lb = left.as_bytes();
    let rb = right.as_bytes();
    if lb.len() < 2 || rb.len() < 2 {
        return 0.0;
    }

    let mut counts: HashMap<[u8; 2], usize> = HashMap::with_capacity(lb.len());
    for win in lb.windows(2) {
        *counts.entry([win[0], win[1]]).or_insert(0) += 1;
    }
    let mut matches = 0usize;
    for win in rb.windows(2) {
        if let Some(avail) = counts.get_mut(&[win[0], win[1]])
            && *avail > 0
        {
            matches += 1;
            *avail -= 1;
        }
    }
    (2 * matches) as f64 / (lb.len() + rb.len() - 2) as f64
}

pub fn events_probably_duplicate(left: &CalendarEvent, right: &CalendarEvent) -> bool {
    if left.source == right.source || left.country != right.country {
        return false;
    }
    let (Some(ldt), Some(rdt)) = (try_parse_utc(&left.utc_dt), try_parse_utc(&right.utc_dt)) else {
        return false;
    };
    if ldt.duration_since(rdt).abs() > DUPLICATE_WINDOW {
        return false;
    }

    let ln = normalized_name(&left.event_name);
    let rn = normalized_name(&right.event_name);
    if ln.is_empty() || rn.is_empty() {
        return false;
    }
    if ln == rn {
        return true;
    }
    let (shorter, longer) = if ln.len() <= rn.len() {
        (&ln, &rn)
    } else {
        (&rn, &ln)
    };
    if shorter.len() >= 8 && longer.contains(shorter.as_str()) {
        return true;
    }
    bigram_dice(&ln, &rn) >= DUPLICATE_DICE_THRESHOLD
}

pub fn build_duplicate_groups(events: &[CalendarEvent]) -> HashMap<EventIdentity, String> {
    if events.len() < 2 {
        return HashMap::new();
    }

    let mut parents: Vec<usize> = (0..events.len()).collect();

    fn find(parents: &mut [usize], mut cur: usize) -> usize {
        while parents[cur] != cur {
            parents[cur] = parents[parents[cur]];
            cur = parents[cur];
        }
        cur
    }

    fn unite(parents: &mut [usize], l: usize, r: usize) {
        let rl = find(parents, l);
        let rr = find(parents, r);
        if rl != rr {
            parents[rr] = rl;
        }
    }

    let mut buckets: HashMap<&str, Vec<(Timestamp, usize)>> = HashMap::new();
    for (idx, ev) in events.iter().enumerate() {
        if let Some(ts) = try_parse_utc(&ev.utc_dt) {
            buckets
                .entry(ev.country.as_str())
                .or_default()
                .push((ts, idx));
        }
    }

    for bucket in buckets.values_mut() {
        bucket.sort_unstable();
        for pos in 0..bucket.len() {
            let (stamp, left_idx) = bucket[pos];
            for &(other_stamp, right_idx) in &bucket[(pos + 1)..] {
                if other_stamp.duration_since(stamp) > DUPLICATE_WINDOW {
                    break;
                }
                if events_probably_duplicate(&events[left_idx], &events[right_idx]) {
                    unite(&mut parents, left_idx, right_idx);
                }
            }
        }
    }

    // Preserve deterministic first-seen group ordering (matches Python dict insertion order).
    let mut group_order: Vec<usize> = Vec::new();
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for idx in 0..events.len() {
        let root = find(&mut parents, idx);
        members
            .entry(root)
            .or_insert_with(|| {
                group_order.push(root);
                Vec::new()
            })
            .push(idx);
    }

    let mut result = HashMap::new();
    let mut serial = 1usize;
    for root in group_order {
        if let Some(group) = members.get(&root) {
            if group.len() < 2 {
                continue;
            }
            let label = format!("D{serial}");
            serial += 1;
            for &idx in group {
                result.insert(event_identity(&events[idx]), label.clone());
            }
        }
    }
    result
}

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

#[inline]
fn push_casefolded_char(out: &mut String, ch: char) {
    if ch.is_ascii() {
        out.push(ch.to_ascii_lowercase());
        return;
    }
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

/// Unicode casefolding helper matching Python's `str.casefold()` for Latin/Greek/German/Turkish edge cases.
pub fn casefold_str(input: &str) -> String {
    if input.is_ascii() {
        return input.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        push_casefolded_char(&mut out, ch);
    }
    out
}

pub(crate) fn casefold_into(input: &str, out: &mut String) {
    if input.is_ascii() {
        out.reserve(input.len());
        for b in input.bytes() {
            out.push(b.to_ascii_lowercase() as char);
        }
        return;
    }
    out.reserve(input.len());
    for ch in input.chars() {
        push_casefolded_char(out, ch);
    }
}

pub fn normalized_name(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_was_space = true;
    if value.is_ascii() {
        for b in value.bytes() {
            if b.is_ascii_alphanumeric() {
                out.push(b.to_ascii_lowercase() as char);
                last_was_space = false;
            } else if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        }
    } else {
        let mut scratch = String::with_capacity(8);
        for ch in value.nfkd() {
            if canonical_combining_class(ch) != 0 {
                continue;
            }
            scratch.clear();
            push_casefolded_char(&mut scratch, ch);
            for fc in scratch.chars() {
                if fc.is_ascii_alphanumeric() {
                    out.push(fc);
                    last_was_space = false;
                } else if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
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

    let mut l_bg: Vec<u16> = lb
        .windows(2)
        .map(|w| u16::from_be_bytes([w[0], w[1]]))
        .collect();
    let mut r_bg: Vec<u16> = rb
        .windows(2)
        .map(|w| u16::from_be_bytes([w[0], w[1]]))
        .collect();
    l_bg.sort_unstable();
    r_bg.sort_unstable();

    let (mut i, mut j, mut matches) = (0usize, 0usize, 0usize);
    while i < l_bg.len() && j < r_bg.len() {
        match l_bg[i].cmp(&r_bg[j]) {
            std::cmp::Ordering::Equal => {
                matches += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    (2 * matches) as f64 / (lb.len() + rb.len() - 2) as f64
}

fn names_probably_duplicate(ln: &str, rn: &str) -> bool {
    if ln.is_empty() || rn.is_empty() {
        return false;
    }
    if ln == rn {
        return true;
    }
    let (shorter, longer) = if ln.len() <= rn.len() {
        (ln, rn)
    } else {
        (rn, ln)
    };
    if shorter.len() >= 8 && longer.contains(shorter) {
        return true;
    }
    bigram_dice(ln, rn) >= DUPLICATE_DICE_THRESHOLD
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
    names_probably_duplicate(&ln, &rn)
}

pub fn build_duplicate_groups(events: &[CalendarEvent]) -> HashMap<EventIdentity, String> {
    if events.len() < 2 {
        return HashMap::new();
    }
    let timestamps: Vec<Option<Timestamp>> = events
        .iter()
        .map(|ev| try_parse_utc(&ev.utc_dt))
        .collect();
    build_duplicate_groups_with_ts(events, &timestamps)
}

pub(crate) fn build_duplicate_groups_with_ts(
    events: &[CalendarEvent],
    timestamps: &[Option<Timestamp>],
) -> HashMap<EventIdentity, String> {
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
    for (idx, (ev, &ts)) in events.iter().zip(timestamps.iter()).enumerate() {
        if let Some(ts) = ts {
            buckets
                .entry(ev.country.as_str())
                .or_default()
                .push((ts, idx));
        }
    }

    // Lazily compute normalized_name at most once per event that actually has a cross-source neighbor.
    let mut norm_cache: Vec<Option<String>> = vec![None; events.len()];

    for bucket in buckets.values_mut() {
        bucket.sort_unstable();
        for pos in 0..bucket.len() {
            let (stamp, left_idx) = bucket[pos];
            let left_src = events[left_idx].source;
            for &(other_stamp, right_idx) in &bucket[(pos + 1)..] {
                if other_stamp.duration_since(stamp) > DUPLICATE_WINDOW {
                    break;
                }
                if left_src == events[right_idx].source {
                    continue;
                }
                if norm_cache[left_idx].is_none() {
                    norm_cache[left_idx] = Some(normalized_name(&events[left_idx].event_name));
                }
                if norm_cache[right_idx].is_none() {
                    norm_cache[right_idx] = Some(normalized_name(&events[right_idx].event_name));
                }
                let ln = norm_cache[left_idx].as_deref().unwrap();
                let rn = norm_cache[right_idx].as_deref().unwrap();
                if names_probably_duplicate(ln, rn) {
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

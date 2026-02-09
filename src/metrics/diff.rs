//! Diff utilities: resampling, alignment, and delta computation for metrics.

use super::format::{format_human_timestamp, format_timedelta, parse_timestamp};
use super::types::*;

/// Options controlling diff rendering.
pub struct DiffOpts {
    pub points: usize,
    pub show_all: bool,
    pub show_timestamps: bool,
}

// ============================================================================
// Delta computation
// ============================================================================

/// Compute the numeric delta between two metric values, if both are numeric.
pub fn delta_f64(base: &MetricValue, current: &MetricValue) -> Option<f64> {
    Some(current.as_f64()? - base.as_f64()?)
}

/// Compute a textual delta between two metric values.
fn compute_delta(base: &MetricValue, current: &MetricValue) -> String {
    // Preserve integer formatting when both sides are integers.
    if let (MetricValue::Int(b), MetricValue::Int(c)) = (base, current) {
        return format!("{:+}", c - b);
    }
    match delta_f64(base, current) {
        Some(d) => format!("{:+.4}", d),
        None => String::new(),
    }
}

/// Compute delta string from optional metric values.
/// Returns empty string if either side is missing or non-numeric.
pub fn compute_delta_opt(base: Option<&MetricValue>, current: Option<&MetricValue>) -> String {
    match (base, current) {
        (Some(b), Some(c)) => compute_delta(b, c),
        _ => String::new(),
    }
}

// ============================================================================
// Multi-way resampling
// ============================================================================

/// Build aligned samples across multiple timeseries using nearest-neighbor
/// resampling. All series are aligned to a shared duration axis.
pub fn build_resampled_multi<'a>(
    series: &[Option<&'a Timeseries>],
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> Vec<(String, Vec<Option<&'a TimeseriesPoint>>)> {
    let max_len = series
        .iter()
        .filter_map(|s| s.map(|ts| ts.points.len()))
        .max()
        .unwrap_or(0);

    if max_len == 0 {
        return vec![];
    }

    let sample_count = if show_all { max_len } else { points.max(2) };

    let series_times: Vec<Vec<Option<i128>>> = series
        .iter()
        .map(|s| {
            s.map(|ts| {
                ts.points
                    .iter()
                    .map(|p| parse_timestamp(&p.timestamp))
                    .collect()
            })
            .unwrap_or_default()
        })
        .collect();

    let durations: Vec<i128> = series_times
        .iter()
        .map(|times| range_from_times(times).map(|(s, e)| e - s).unwrap_or(0))
        .collect();

    let duration_max = durations.iter().copied().max().unwrap_or(0);

    let mut out = Vec::new();

    for i in 0..sample_count {
        let frac = if sample_count <= 1 {
            0.0
        } else {
            i as f64 / (sample_count - 1) as f64
        };
        let delta = if duration_max > 0 {
            (duration_max as f64 * frac) as i128
        } else {
            0
        };

        let mut aligned = Vec::new();
        for (idx, s) in series.iter().enumerate() {
            let p = s.and_then(|ts| {
                resample_point_by_delta(ts, &series_times[idx], delta, durations[idx])
            });
            aligned.push(p);
        }

        let time_label = if show_timestamps {
            aligned
                .iter()
                .flatten()
                .next()
                .map(|p| format_human_timestamp(&p.timestamp))
                .unwrap_or_default()
        } else if duration_max > 0 {
            format_timedelta(delta)
        } else {
            format!("+{}pt", i)
        };

        out.push((time_label, aligned));
    }

    out
}

// ============================================================================
// Resampling internals
// ============================================================================

fn range_from_times(times: &[Option<i128>]) -> Option<(i128, i128)> {
    let mut min = None;
    let mut max = None;
    for t in times.iter().flatten() {
        min = Some(min.map(|m: i128| m.min(*t)).unwrap_or(*t));
        max = Some(max.map(|m: i128| m.max(*t)).unwrap_or(*t));
    }
    match (min, max) {
        (Some(s), Some(e)) => Some((s, e)),
        _ => None,
    }
}

fn resample_point_by_delta<'a>(
    ts: &'a Timeseries,
    times: &[Option<i128>],
    delta: i128,
    duration: i128,
) -> Option<&'a TimeseriesPoint> {
    if ts.points.is_empty() {
        return None;
    }

    if duration > 0 && delta > duration {
        return None;
    }

    if duration > 0 {
        let start = times.iter().flatten().next().copied()?;
        let end = start + duration;
        let target = (start + delta).min(end);
        let mut best_idx = None;
        let mut best_diff = i128::MAX;
        for (idx, t) in times.iter().enumerate() {
            if let Some(t) = t {
                let diff = (*t - target).abs();
                if diff < best_diff {
                    best_diff = diff;
                    best_idx = Some(idx);
                }
            }
        }
        if let Some(idx) = best_idx {
            return ts.points.get(idx);
        }
    }

    let idx = if duration > 0 {
        ((ts.points.len() - 1) as f64 * (delta as f64 / duration as f64)).round() as usize
    } else {
        ts.points.len().saturating_sub(1)
    };
    ts.points.get(idx)
}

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
        Some(d) => format!("{d:+.4}"),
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
            format!("+{i}pt")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::types::{MetricValue, Timeseries, TimeseriesPoint};
    use indexmap::IndexMap;

    // ========================================================================
    // Delta computation
    // ========================================================================

    #[test]
    fn delta_int_int() {
        let d = delta_f64(&MetricValue::Int(10), &MetricValue::Int(15));
        assert_eq!(d, Some(5.0));
    }

    #[test]
    fn delta_float_float() {
        let d = delta_f64(&MetricValue::Float(0.5), &MetricValue::Float(0.8));
        assert!((d.unwrap() - 0.3).abs() < 1e-10);
    }

    #[test]
    fn delta_int_float_mixed() {
        let d = delta_f64(&MetricValue::Int(10), &MetricValue::Float(10.5));
        assert_eq!(d, Some(0.5));
    }

    #[test]
    fn delta_string_returns_none() {
        let d = delta_f64(
            &MetricValue::String("a".into()),
            &MetricValue::String("b".into()),
        );
        assert_eq!(d, None);
    }

    #[test]
    fn compute_delta_opt_int_preserves_integer_format() {
        let result = compute_delta_opt(Some(&MetricValue::Int(10)), Some(&MetricValue::Int(15)));
        assert_eq!(result, "+5");
    }

    #[test]
    fn compute_delta_opt_float_uses_four_decimals() {
        let result = compute_delta_opt(
            Some(&MetricValue::Float(0.5)),
            Some(&MetricValue::Float(0.8)),
        );
        assert_eq!(result, "+0.3000");
    }

    #[test]
    fn compute_delta_opt_missing_base() {
        let result = compute_delta_opt(None, Some(&MetricValue::Int(5)));
        assert_eq!(result, "");
    }

    #[test]
    fn compute_delta_opt_missing_current() {
        let result = compute_delta_opt(Some(&MetricValue::Int(5)), None);
        assert_eq!(result, "");
    }

    #[test]
    fn compute_delta_opt_both_missing() {
        let result = compute_delta_opt(None, None);
        assert_eq!(result, "");
    }

    #[test]
    fn compute_delta_opt_string_empty() {
        let result = compute_delta_opt(
            Some(&MetricValue::String("a".into())),
            Some(&MetricValue::String("b".into())),
        );
        assert_eq!(result, "");
    }

    #[test]
    fn compute_delta_opt_negative() {
        let result = compute_delta_opt(Some(&MetricValue::Int(15)), Some(&MetricValue::Int(10)));
        assert_eq!(result, "-5");
    }

    // ========================================================================
    // Timeseries resampling helpers
    // ========================================================================

    /// Build a timeseries with evenly-spaced RFC3339 timestamps, 1 minute apart.
    fn make_ts(n: usize) -> Timeseries {
        Timeseries {
            points: (0..n)
                .map(|i| {
                    let mut values = IndexMap::new();
                    values.insert("loss".to_string(), MetricValue::Float(1.0 - i as f64 * 0.1));
                    TimeseriesPoint {
                        timestamp: format!("2024-01-01T00:{:02}:00Z", i),
                        values,
                    }
                })
                .collect(),
        }
    }

    // ========================================================================
    // Timeseries resampling: build_resampled_multi
    // ========================================================================

    #[test]
    fn resample_two_equal_length() {
        let a = make_ts(5);
        let b = make_ts(5);
        let series = vec![Some(&a), Some(&b)];
        let result = build_resampled_multi(&series, 5, false, false);
        assert_eq!(result.len(), 5);
        // Both series should have a point at every row
        for (_, aligned) in &result {
            assert!(aligned[0].is_some());
            assert!(aligned[1].is_some());
        }
    }

    #[test]
    fn resample_different_lengths() {
        let a = make_ts(10); // 0–9 minutes
        let b = make_ts(3); // 0–2 minutes
        let series = vec![Some(&a), Some(&b)];
        let result = build_resampled_multi(&series, 5, false, false);
        assert_eq!(result.len(), 5);
        // Longer series should always have a point
        for (_, aligned) in &result {
            assert!(aligned[0].is_some(), "longer series should always have a point");
        }
        // Shorter series: has data for early samples, None beyond its duration
        assert!(result[0].1[1].is_some(), "shorter series should have point at start");
        let none_count = result.iter().filter(|(_, a)| a[1].is_none()).count();
        assert!(none_count > 0, "shorter series should have None beyond its duration");
    }

    #[test]
    fn resample_one_empty_series() {
        let a = make_ts(5);
        let empty = Timeseries { points: vec![] };
        let series = vec![Some(&a), Some(&empty)];
        let result = build_resampled_multi(&series, 5, false, false);
        assert_eq!(result.len(), 5);
        for (_, aligned) in &result {
            assert!(aligned[0].is_some());
            assert!(aligned[1].is_none(), "empty series should produce None");
        }
    }

    #[test]
    fn resample_single_point_duration_zero() {
        let a = make_ts(1);
        let b = make_ts(1);
        let series = vec![Some(&a), Some(&b)];
        let result = build_resampled_multi(&series, 3, false, false);
        // With duration=0, should still produce rows without panicking
        assert!(!result.is_empty());
        // At least the first row should have points
        assert!(result[0].1[0].is_some());
        assert!(result[0].1[1].is_some());
    }

    #[test]
    fn resample_exact_sample_count() {
        let a = make_ts(50);
        let series = vec![Some(&a)];
        let result = build_resampled_multi(&series, 7, false, false);
        assert_eq!(result.len(), 7);
    }

    #[test]
    fn resample_show_all() {
        let a = make_ts(10);
        let b = make_ts(5);
        let series = vec![Some(&a), Some(&b)];
        let result = build_resampled_multi(&series, 3, true, false);
        // show_all=true → should return max_len (10) rows, ignoring points param
        assert_eq!(result.len(), 10);
    }

    #[test]
    fn resample_timestamp_labels() {
        let a = make_ts(5);
        let series = vec![Some(&a)];

        // With show_timestamps=true → labels are formatted timestamps
        let with_ts = build_resampled_multi(&series, 3, false, true);
        assert!(
            with_ts[0].0.contains("2024"),
            "expected timestamp label, got: {}",
            with_ts[0].0
        );

        // With show_timestamps=false → labels are relative deltas
        let without_ts = build_resampled_multi(&series, 3, false, false);
        assert!(
            without_ts[0].0.starts_with('+'),
            "expected relative delta label, got: {}",
            without_ts[0].0
        );
    }

    #[test]
    fn resample_all_none_series() {
        let series: Vec<Option<&Timeseries>> = vec![None, None];
        let result = build_resampled_multi(&series, 5, false, false);
        // max_len is 0 → empty result
        assert!(result.is_empty());
    }

    #[test]
    fn resample_first_and_last_points_correspond() {
        // Verify that the first and last sampled rows correspond to the
        // start and end of the timeseries, not arbitrary midpoints.
        let a = make_ts(10);
        let series = vec![Some(&a)];
        let result = build_resampled_multi(&series, 5, false, false);
        // First row should be near point 0
        let first_ts = &result[0].1[0].unwrap().timestamp;
        assert_eq!(first_ts, "2024-01-01T00:00:00Z");
        // Last row should be near point 9
        let last_ts = &result[4].1[0].unwrap().timestamp;
        assert_eq!(last_ts, "2024-01-01T00:09:00Z");
    }
}

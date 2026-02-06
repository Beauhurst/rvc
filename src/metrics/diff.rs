//! Diff formatting and computation for metrics.

use super::format::{
    format_human_timestamp, format_parsed_metric_with_options, format_timedelta,
    metric_value_to_json, parse_timestamp, truncate,
};
use super::types::*;
use indexmap::IndexMap;

/// Format a timeseries diff as markdown, including metadata and sampled rows.
pub fn format_timeseries_diff_markdown(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };

    let start_delta = match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => "".to_string(),
    };
    let end_delta = match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => "".to_string(),
    };
    let duration_delta = match (
        parse_timestamp(base_end),
        parse_timestamp(base_start),
        parse_timestamp(curr_end),
        parse_timestamp(curr_start),
    ) {
        (Some(be), Some(bs), Some(ce), Some(cs)) => format_timedelta((ce - cs) - (be - bs)),
        _ => "".to_string(),
    };
    let points_delta = (current.points.len() as i64) - (base.points.len() as i64);

    let mut header_builder = tabled::builder::Builder::default();
    header_builder.push_record(["field", "base", "current", "Δ"]);
    header_builder.push_record([
        "start",
        format_human_timestamp(base_start).as_str(),
        format_human_timestamp(curr_start).as_str(),
        start_delta.as_str(),
    ]);
    header_builder.push_record([
        "end",
        format_human_timestamp(base_end).as_str(),
        format_human_timestamp(curr_end).as_str(),
        end_delta.as_str(),
    ]);
    header_builder.push_record([
        "duration",
        base_duration.as_str(),
        curr_duration.as_str(),
        duration_delta.as_str(),
    ]);
    header_builder.push_record([
        "points",
        base.points.len().to_string().as_str(),
        current.points.len().to_string().as_str(),
        points_delta.to_string().as_str(),
    ]);
    let header_table = header_builder
        .build()
        .with(tabled::settings::Style::markdown())
        .to_string();

    let mut columns = base.columns();
    for col in current.columns() {
        if !columns.contains(&col) {
            columns.push(col);
        }
    }

    let time_label = if show_timestamps { "time" } else { "Δt" };
    let mut headers = Vec::new();
    headers.push(time_label.to_string());
    for col in &columns {
        headers.push(format!("base.{}", col));
        headers.push(format!("curr.{}", col));
        headers.push("Δ".to_string());
    }

    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);
    let mut rows = Vec::new();
    for (delta_display, base_point, curr_point) in samples {
        let mut row = Vec::new();
        row.push(delta_display);
        for col in &columns {
            let base_val = base_point.and_then(|p| p.values.get(col));
            let curr_val = curr_point.and_then(|p| p.values.get(col));
            let base_str = base_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let curr_str = curr_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };
            row.push(base_str);
            row.push(curr_str);
            row.push(delta);
        }
        rows.push(row);
    }

    let mut builder = tabled::builder::Builder::default();
    builder.push_record(headers);
    for row in rows {
        builder.push_record(row);
    }
    let table = builder
        .build()
        .with(tabled::settings::Style::markdown())
        .to_string();

    format!("{}\n\n{}", header_table, table)
}

fn format_timeseries_diff(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> String {
    let mut out = String::new();

    let mut columns = base.columns();
    for col in current.columns() {
        if !columns.contains(&col) {
            columns.push(col);
        }
    }

    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let start_delta = match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
        (Some(b), Some(c)) => format!("({})", format_timedelta(c - b)),
        _ => "".to_string(),
    };

    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let end_delta = match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
        (Some(b), Some(c)) => format!("({})", format_timedelta(c - b)),
        _ => "".to_string(),
    };

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let duration_delta = match (
        parse_timestamp(base_end).and_then(|e| parse_timestamp(base_start).map(|s| e - s)),
        parse_timestamp(curr_end).and_then(|e| parse_timestamp(curr_start).map(|s| e - s)),
    ) {
        (Some(b), Some(c)) => format!("({})", format_timedelta(c - b)),
        _ => "".to_string(),
    };

    let count_delta = current.points.len() as isize - base.points.len() as isize;

    out.push_str(&format!(
        "start: {} → {} {}\n",
        format_human_timestamp(base_start),
        format_human_timestamp(curr_start),
        start_delta
    ));
    out.push_str(&format!(
        "end: {} → {} {}\n",
        format_human_timestamp(base_end),
        format_human_timestamp(curr_end),
        end_delta
    ));
    out.push_str(&format!(
        "duration: {} → {} {}\n",
        base_duration, curr_duration, duration_delta
    ));
    out.push_str(&format!(
        "points: {} → {} ({:+})\n",
        base.points.len(),
        current.points.len(),
        count_delta
    ));

    let time_label = if show_timestamps { "time" } else { "Δt" };
    out.push_str(&format!("{:>10}", time_label));
    for col in &columns {
        out.push(' ');
        out.push_str(&format!(
            "{:>12} {:>12} {:>10}",
            truncate(&format!("base.{}", col), 12),
            truncate(&format!("curr.{}", col), 12),
            "Δ"
        ));
    }
    out.push('\n');

    out.push_str(&format!("{:->10}", ""));
    for _ in &columns {
        out.push(' ');
        out.push_str(&format!("{:->12} {:->12} {:->10}", "", "", ""));
    }
    out.push('\n');

    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);

    for (delta_display, base_point, curr_point) in samples {
        out.push_str(&format!("{:>10}", truncate(&delta_display, 10)));

        for col in &columns {
            let base_val = base_point.and_then(|p| p.values.get(col));
            let curr_val = curr_point.and_then(|p| p.values.get(col));
            let base_str = base_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let curr_str = curr_val.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };

            out.push(' ');
            out.push_str(&format!(
                "{:>12} {:>12} {:>10}",
                truncate(&base_str, 12),
                truncate(&curr_str, 12),
                truncate(&delta, 10)
            ));
        }
        out.push('\n');
    }

    out
}

fn build_resampled_pairs<'a>(
    base: &'a Timeseries,
    current: &'a Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> Vec<(String, Option<&'a TimeseriesPoint>, Option<&'a TimeseriesPoint>)> {
    let base_len = base.points.len();
    let curr_len = current.points.len();

    if base_len == 0 && curr_len == 0 {
        return vec![];
    }

    let sample_count = if show_all {
        base_len.max(curr_len)
    } else {
        points.max(2)
    };

    let base_times: Vec<Option<i128>> = base
        .points
        .iter()
        .map(|p| parse_timestamp(&p.timestamp))
        .collect();
    let curr_times: Vec<Option<i128>> = current
        .points
        .iter()
        .map(|p| parse_timestamp(&p.timestamp))
        .collect();

    let base_time_range = range_from_times(&base_times);
    let curr_time_range = range_from_times(&curr_times);

    let duration_base = base_time_range.map(|(s, e)| e - s).unwrap_or(0);
    let duration_curr = curr_time_range.map(|(s, e)| e - s).unwrap_or(0);
    let duration_max = duration_base.max(duration_curr);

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

        let base_point = resample_point_by_delta(base, &base_times, delta, duration_base);
        let curr_point = resample_point_by_delta(current, &curr_times, delta, duration_curr);

        let delta_display = if show_timestamps {
            base_point
                .or(curr_point)
                .map(|p| format_human_timestamp(&p.timestamp))
                .unwrap_or_default()
        } else if duration_max > 0 {
            format_timedelta(delta)
        } else {
            format!("+{}pt", i)
        };

        out.push((delta_display, base_point, curr_point));
    }

    out
}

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

/// Convert a timeseries diff into structured JSON output.
pub fn timeseries_diff_to_json(
    base: &Timeseries,
    current: &Timeseries,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
) -> serde_json::Value {
    let base_start = base.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_start = current.points.first().map(|p| p.timestamp.as_str()).unwrap_or("");
    let base_end = base.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");
    let curr_end = current.points.last().map(|p| p.timestamp.as_str()).unwrap_or("");

    let base_duration = match (parse_timestamp(base_start), parse_timestamp(base_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let curr_duration = match (parse_timestamp(curr_start), parse_timestamp(curr_end)) {
        (Some(s), Some(e)) => format_timedelta(e - s),
        _ => "".to_string(),
    };
    let duration_delta = match (
        parse_timestamp(base_end).and_then(|e| parse_timestamp(base_start).map(|s| e - s)),
        parse_timestamp(curr_end).and_then(|e| parse_timestamp(curr_start).map(|s| e - s)),
    ) {
        (Some(b), Some(c)) => format_timedelta(c - b),
        _ => "".to_string(),
    };

    let base_meta = serde_json::json!({
        "points": base.points.len(),
        "start": format_human_timestamp(base_start),
        "end": format_human_timestamp(base_end),
        "duration": base_duration,
    });
    let current_meta = serde_json::json!({
        "points": current.points.len(),
        "start": format_human_timestamp(curr_start),
        "end": format_human_timestamp(curr_end),
        "duration": curr_duration,
    });
    let delta_meta = serde_json::json!({
        "points": (current.points.len() as i64) - (base.points.len() as i64),
        "start": match (parse_timestamp(base_start), parse_timestamp(curr_start)) {
            (Some(b), Some(c)) => format_timedelta(c - b),
            _ => "".to_string(),
        },
        "end": match (parse_timestamp(base_end), parse_timestamp(curr_end)) {
            (Some(b), Some(c)) => format_timedelta(c - b),
            _ => "".to_string(),
        },
        "duration": duration_delta,
    });

    let mut columns = base.columns();
    for col in current.columns() {
        if !columns.contains(&col) {
            columns.push(col);
        }
    }

    let samples = build_resampled_pairs(base, current, points, show_all, show_timestamps);
    let mut sample_values = Vec::new();
    for (delta_display, base_point, curr_point) in samples {
        let mut entry = serde_json::Map::new();
        entry.insert("time".to_string(), serde_json::Value::String(delta_display));

        let mut base_vals = serde_json::Map::new();
        let mut curr_vals = serde_json::Map::new();
        let mut delta_vals = serde_json::Map::new();

        for col in &columns {
            let base_val = base_point.and_then(|p| p.values.get(col));
            let curr_val = curr_point.and_then(|p| p.values.get(col));
            base_vals.insert(
                col.clone(),
                base_val
                    .map(metric_value_to_json)
                    .unwrap_or(serde_json::Value::Null),
            );
            curr_vals.insert(
                col.clone(),
                curr_val
                    .map(metric_value_to_json)
                    .unwrap_or(serde_json::Value::Null),
            );
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };
            delta_vals.insert(col.clone(), serde_json::Value::String(delta));
        }

        entry.insert("base".to_string(), serde_json::Value::Object(base_vals));
        entry.insert("current".to_string(), serde_json::Value::Object(curr_vals));
        entry.insert("delta_values".to_string(), serde_json::Value::Object(delta_vals));

        sample_values.push(serde_json::Value::Object(entry));
    }

    serde_json::json!({
        "kind": "timeseries",
        "base": base_meta,
        "current": current_meta,
        "delta": delta_meta,
        "samples": sample_values
    })
}

/// Format a diff between two metric values.
pub fn format_diff(
    base_label: &str,
    current_label: &str,
    base: &IndexMap<String, IndexMap<String, MetricContent>>,
    current: &IndexMap<String, IndexMap<String, MetricContent>>,
    points: usize,
    show_all: bool,
    show_timestamps: bool,
    label_filter: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("Comparing {} → {}\n\n", base_label, current_label));

    let mut all_keys: Vec<(String, String)> = Vec::new();
    for (step, metrics) in base.iter().chain(current.iter()) {
        for metric in metrics.keys() {
            let key = (step.clone(), metric.clone());
            if !all_keys.contains(&key) {
                all_keys.push(key);
            }
        }
    }

    for (step, metric) in all_keys {
        let base_data = base.get(&step).and_then(|m| m.get(&metric));
        let curr_data = current.get(&step).and_then(|m| m.get(&metric));

        let title = if label_filter.is_empty() {
            format!("{}:{}", step, metric)
        } else {
            format!("{}:{}:{}", step, metric, label_filter.join(":"))
        };
        out.push_str(&format!("{}\n", title));

        match (base_data, curr_data) {
            (None, None) => {}
            (base_opt, curr_opt) => {
                let base_parsed = base_opt
                    .and_then(super::parse::parse_metric)
                    .map(|p| super::format::filter_parsed_metric(&p, label_filter));
                let curr_parsed = curr_opt
                    .and_then(super::parse::parse_metric)
                    .map(|p| super::format::filter_parsed_metric(&p, label_filter));

                match (base_parsed, curr_parsed) {
                    (Some(ParsedMetric::Flat(bf)), Some(ParsedMetric::Flat(cf))) => {
                        out.push_str(&format_flat_compare(&bf, &cf));
                    }
                    (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Timeseries(ct))) => {
                        let diff = format_timeseries_diff(&bt, &ct, points, show_all, show_timestamps);
                        for line in diff.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("  {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Flat(bf)), Some(ParsedMetric::Timeseries(ct))) => {
                        out.push_str("  base (flat):\n");
                        out.push_str(&format_flat_compare(&bf, &FlatMetrics::new()));
                        out.push_str("  current (timeseries):\n");
                        let curr_summary = format_parsed_metric_with_options(
                            "",
                            "",
                            &ParsedMetric::Timeseries(ct),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        for line in curr_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Timeseries(bt)), Some(ParsedMetric::Flat(cf))) => {
                        out.push_str("  base (timeseries):\n");
                        let base_summary = format_parsed_metric_with_options(
                            "",
                            "",
                            &ParsedMetric::Timeseries(bt),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        for line in base_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                        out.push_str("  current (flat):\n");
                        out.push_str(&format_flat_compare(&FlatMetrics::new(), &cf));
                    }
                    (None, Some(ParsedMetric::Flat(cf))) => {
                        out.push_str(&format_flat_compare(&FlatMetrics::new(), &cf));
                    }
                    (Some(ParsedMetric::Flat(bf)), None) => {
                        out.push_str(&format_flat_compare(&bf, &FlatMetrics::new()));
                    }
                    (None, Some(ParsedMetric::Timeseries(ct))) => {
                        out.push_str("  current:\n");
                        let curr_summary = format_parsed_metric_with_options(
                            "",
                            "",
                            &ParsedMetric::Timeseries(ct),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        for line in curr_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Timeseries(bt)), None) => {
                        out.push_str("  base:\n");
                        let base_summary = format_parsed_metric_with_options(
                            "",
                            "",
                            &ParsedMetric::Timeseries(bt),
                            points,
                            show_all,
                            show_timestamps,
                        );
                        for line in base_summary.lines() {
                            if !line.trim().is_empty() {
                                out.push_str(&format!("    {}\n", line));
                            }
                        }
                    }
                    (Some(ParsedMetric::Histogram(bh)), Some(ParsedMetric::Histogram(ch))) => {
                        out.push_str(&format_histogram_diff(&bh, &ch));
                    }
                    (None, Some(ParsedMetric::Histogram(ch))) => {
                        out.push_str(&format_histogram_diff(&Histogram { bins: vec![] }, &ch));
                    }
                    (Some(ParsedMetric::Histogram(bh)), None) => {
                        out.push_str(&format_histogram_diff(&bh, &Histogram { bins: vec![] }));
                    }
                    _ => {
                        let base_content = base_opt.map(|b| b.content.as_str()).unwrap_or("");
                        let curr_content = curr_opt.map(|c| c.content.as_str()).unwrap_or("");
                        if base_content != curr_content {
                            out.push_str(&format!("  base: {}\n", base_content.trim()));
                            out.push_str(&format!("  current: {}\n", curr_content.trim()));
                        } else {
                            out.push_str("  (unchanged)\n");
                        }
                    }
                }
            }
        }
    }

    out
}

fn format_histogram_diff(base: &Histogram, current: &Histogram) -> String {
    let mut out = String::new();

    let mut columns: Vec<String> = base
        .bins
        .iter()
        .chain(current.bins.iter())
        .flat_map(|b| b.values.keys().cloned())
        .collect();
    columns.sort();
    columns.dedup();

    let mut bin_labels: Vec<String> = Vec::new();
    for bin in &base.bins {
        if !bin_labels.contains(&bin.label) {
            bin_labels.push(bin.label.clone());
        }
    }
    for bin in &current.bins {
        if !bin_labels.contains(&bin.label) {
            bin_labels.push(bin.label.clone());
        }
    }

    let base_map: std::collections::HashMap<&str, &HistogramBin> =
        base.bins.iter().map(|b| (b.label.as_str(), b)).collect();
    let curr_map: std::collections::HashMap<&str, &HistogramBin> =
        current.bins.iter().map(|b| (b.label.as_str(), b)).collect();

    out.push_str(&format!("  {:>12}", "bin"));
    for col in &columns {
        out.push_str(&format!(
            " {:>12} {:>12} {:>10}",
            truncate(&format!("base.{}", col), 12),
            truncate(&format!("curr.{}", col), 12),
            "Δ"
        ));
    }
    out.push('\n');

    out.push_str(&format!("  {:->12}", ""));
    for _ in &columns {
        out.push_str(&format!(" {:->12} {:->12} {:->10}", "", "", ""));
    }
    out.push('\n');

    for label in &bin_labels {
        let base_bin = base_map.get(label.as_str());
        let curr_bin = curr_map.get(label.as_str());

        out.push_str(&format!("  {:>12}", truncate(label, 12)));

        for col in &columns {
            let base_val = base_bin.and_then(|b| b.values.get(col));
            let curr_val = curr_bin.and_then(|b| b.values.get(col));

            let base_str = base_val
                .map(|v| v.to_string())
                .unwrap_or_else(|| "∅".to_string());
            let curr_str = curr_val
                .map(|v| v.to_string())
                .unwrap_or_else(|| "∅".to_string());
            let delta = match (base_val, curr_val) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };

            out.push_str(&format!(
                " {:>12} {:>12} {:>10}",
                truncate(&base_str, 12),
                truncate(&curr_str, 12),
                truncate(&delta, 10)
            ));
        }
        out.push('\n');
    }

    out
}

fn format_flat_compare(base: &FlatMetrics, current: &FlatMetrics) -> String {
    let mut out = String::new();

    let mut all_keys: Vec<&String> = base.keys().chain(current.keys()).collect();
    all_keys.sort();
    all_keys.dedup();

    for key in all_keys {
        let b = base.get(key);
        let c = current.get(key);

        let base_str = b.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());
        let curr_str = c.map(|v| v.to_string()).unwrap_or_else(|| "∅".to_string());

        if b == c {
            out.push_str(&format!("  {}: {}\n", key, curr_str));
        } else {
            let delta = match (b, c) {
                (Some(bv), Some(cv)) => compute_delta(bv, cv),
                _ => String::new(),
            };
            out.push_str(&format!("  {}: {} → {} {}\n", key, base_str, curr_str, delta));
        }
    }

    out
}

/// Compute a textual delta between two metric values.
pub fn compute_delta(base: &MetricValue, current: &MetricValue) -> String {
    match (base, current) {
        (MetricValue::Int(b), MetricValue::Int(c)) => {
            let diff = c - b;
            format!("{:+}", diff)
        }
        (MetricValue::Float(b), MetricValue::Float(c)) => {
            let diff = c - b;
            format!("{:+.4}", diff)
        }
        (MetricValue::Int(b), MetricValue::Float(c)) => {
            let bf = *b as f64;
            let diff = c - bf;
            format!("{:+.4}", diff)
        }
        (MetricValue::Float(b), MetricValue::Int(c)) => {
            let cf = *c as f64;
            let diff = cf - b;
            format!("{:+.4}", diff)
        }
        _ => String::new(),
    }
}

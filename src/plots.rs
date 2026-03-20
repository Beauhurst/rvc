//! Vega-Lite chart generation from metrics.
//!
//! Rust handles **data assembly**: parsing metrics, computing deltas, aligning
//! bins, and enriching data points with display labels. The results are
//! Vega-Lite specs (JSON) with inline data, plus optional structured summary
//! tables (2D arrays). All visual rendering is delegated to Vega-Lite in the
//! browser and to the HTML/JS template for summary tables.
//!
//! Templates in `src/templates/` are valid Vega-Lite specs with empty data.
//! Rust parses them as JSON and fills in `data.values`, `title`, and axis
//! titles. No string-based template substitution.
//!
//! Chart layout by metric kind:
//! - **Flat**: horizontal bar grid with delta labels, one panel per metric key.
//! - **Timeseries**: line chart per column, refs as colored lines, summary
//!   stats table below the last column chart.
//! - **Histogram**: row-faceted by ref, shared x-axis, missing bins filled
//!   with 0.

use crate::metrics::{
    delta_f64, format_timedelta, parse_timestamp, summarize_timeseries, MetricContent, MetricValue,
    ParsedMetric,
};
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Value};

// Vega-Lite spec templates (source files live in src/templates/).
const TMPL_FLAT: &str = include_str!("templates/flat.vl.json");
const TMPL_FLAT_GRID: &str = include_str!("templates/flat-grid.vl.json");
const TMPL_TIMESERIES: &str = include_str!("templates/timeseries.vl.json");
const TMPL_HISTOGRAM: &str = include_str!("templates/histogram.vl.json");
const TMPL_HISTOGRAM_ROW: &str = include_str!("templates/histogram-row.vl.json");
const TMPL_HTML: &str = include_str!("templates/plots.html");
const TMPL_POLL_JS: &str = include_str!("templates/plots-poll.js");

/// Metrics grouped by ref label: `(ref_label, step → metric_name → content)`.
pub type RefMetrics = (String, IndexMap<String, IndexMap<String, MetricContent>>);

/// Target base width for all chart SVGs.
const BASE_SVG_WIDTH: usize = 1270;

// ============================================================================
// Public types
// ============================================================================

/// A single renderable chart with its Vega-Lite spec and optional summary.
#[derive(Debug, Clone)]
pub struct Chart {
    pub title: String,
    pub step: String,
    pub spec: Value,
    /// Optional summary table: a 2D array where the first row is headers
    /// and subsequent rows are data. Rendered as an HTML table by the JS
    /// template, not by Rust.
    pub summary: Option<Value>,
}

/// A chart entry for JSON serialization within a section.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ChartEntry {
    pub spec: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Value>,
}

/// A section grouping charts by step, for page layout.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Section {
    pub step: String,
    pub charts: Vec<ChartEntry>,
}

// ============================================================================
// Chart building
// ============================================================================

/// Build charts from metrics grouped by ref label.
///
/// Each entry in `metrics_by_ref` is `(ref_label, step→metric→content)`.
/// The first entry is treated as the base ref for delta computation.
pub fn build_charts(
    metrics_by_ref: &[RefMetrics],
) -> Vec<Chart> {
    let keys = collect_metric_keys(metrics_by_ref);
    let mut charts = Vec::new();

    for (step, metric) in &keys {
        let parsed_by_ref: Vec<(String, Option<ParsedMetric>)> = metrics_by_ref
            .iter()
            .map(|(ref_name, all_metrics)| {
                let parsed = all_metrics
                    .get(step)
                    .and_then(|m| m.get(metric))
                    .and_then(crate::metrics::parse_metric);
                (ref_name.clone(), parsed)
            })
            .collect();

        let title = format!("{step}:{metric}");
        charts.extend(charts_for_metric(step, &title, &parsed_by_ref));
    }

    charts
}

/// Group charts into sections by step name. Summaries travel with their chart.
pub fn group_into_sections(charts: &[Chart]) -> Vec<Section> {
    let mut sections: IndexMap<String, Vec<ChartEntry>> = IndexMap::new();
    for chart in charts {
        sections
            .entry(chart.step.clone())
            .or_default()
            .push(ChartEntry {
                spec: chart.spec.clone(),
                summary: chart.summary.clone(),
            });
    }
    sections
        .into_iter()
        .map(|(step, charts)| Section { step, charts })
        .collect()
}

/// Collect unique (step, metric) keys in first-seen order across all refs.
fn collect_metric_keys(
    metrics_by_ref: &[RefMetrics],
) -> Vec<(String, String)> {
    let mut keys = IndexSet::new();
    for (_, metrics) in metrics_by_ref {
        for (step, step_metrics) in metrics {
            for metric in step_metrics.keys() {
                keys.insert((step.clone(), metric.clone()));
            }
        }
    }
    keys.into_iter().collect()
}

fn charts_for_metric(
    step: &str,
    title: &str,
    parsed_by_ref: &[(String, Option<ParsedMetric>)],
) -> Vec<Chart> {
    let first_kind = parsed_by_ref.iter().find_map(|(_, p)| p.as_ref());

    match first_kind {
        Some(ParsedMetric::Timeseries(_)) => timeseries_charts(step, title, parsed_by_ref),
        Some(ParsedMetric::Flat(_)) => flat_charts(step, title, parsed_by_ref),
        Some(ParsedMetric::Histogram(_)) => histogram_charts(step, title, parsed_by_ref),
        None => vec![],
    }
}

// ============================================================================
// Shared helpers
// ============================================================================

/// Format a number with adaptive decimal places based on magnitude.
fn format_number_smart(v: f64) -> String {
    let abs = v.abs();
    let decimals = if abs >= 100.0 {
        1
    } else if abs >= 10.0 {
        2
    } else if abs >= 1.0 {
        3
    } else if abs >= 0.1 {
        4
    } else {
        6
    };

    let mut s = format!("{v:.decimals$}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        "0".to_string()
    } else {
        s
    }
}

/// Format the delta between base and current metric values using adaptive
/// decimal formatting. Returns empty string if either side is non-numeric
/// or the delta is ≈0.
fn format_metric_delta(base: &MetricValue, current: &MetricValue) -> String {
    match delta_f64(base, current) {
        Some(d) if d.abs() < 1e-12 => String::new(),
        Some(d) => {
            let sign = if d >= 0.0 { "+" } else { "-" };
            format!("{}{}", sign, format_number_smart(d.abs()))
        }
        None => String::new(),
    }
}

/// Strip the "step:" prefix from "step:metric" titles.
fn metric_display_name(title: &str) -> &str {
    title.split_once(':').map(|(_, m)| m).unwrap_or(title)
}

/// Compute flat panel height proportional to number of rows (refs).
fn flat_panel_height(row_count: usize) -> usize {
    let rows = row_count.max(1);
    28 * rows + 28
}

fn compact_timedelta_label(label: &str) -> String {
    let idx = label
        .char_indices()
        .find(|(_, c)| c.is_ascii_alphabetic() || *c == 'µ')
        .map(|(i, _)| i);
    let Some(i) = idx else {
        return label.to_string();
    };

    let (num, unit) = label.split_at(i);
    if let Ok(v) = num.parse::<f64>() {
        format!("{}{}", format_number_smart(v), unit)
    } else {
        label.to_string()
    }
}

fn ref_color_scale(ref_order: &[String], base_ref: &str) -> Value {
    let palette = [
        "#1b9e77", "#d95f02", "#7570b3", "#e7298a", "#66a61e", "#e6ab02", "#a6761d",
    ];
    // Dark2's final neutral tone for base series.
    let base_color = "#666666";

    let mut p = 0usize;
    let mut range = Vec::new();
    for r in ref_order {
        if r == base_ref {
            range.push(Value::String(base_color.to_string()));
        } else {
            range.push(Value::String(palette[p % palette.len()].to_string()));
            p += 1;
        }
    }
    json!({ "domain": ref_order, "range": range })
}

fn sort_hist_bins(bins: &mut [String]) {
    fn bin_key(s: &str) -> Option<f64> {
        let head = s.split("..").next().unwrap_or(s).trim();
        head.parse::<f64>().ok()
    }

    bins.sort_by(|a, b| match (bin_key(a), bin_key(b)) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
        _ => a.cmp(b),
    });
}

// ============================================================================
// Timeseries — line chart + structured summary table
// ============================================================================

fn timeseries_charts(
    step: &str,
    title: &str,
    parsed_by_ref: &[(String, Option<ParsedMetric>)],
) -> Vec<Chart> {
    let mut columns = IndexSet::new();
    for (_, parsed) in parsed_by_ref {
        if let Some(ParsedMetric::Timeseries(ts)) = parsed {
            for col in ts.columns() {
                columns.insert(col);
            }
        }
    }
    columns.sort();

    let summary = build_timeseries_summary(parsed_by_ref);
    let ref_names: Vec<String> = parsed_by_ref.iter().map(|(r, _)| r.clone()).collect();
    let base_ref = ref_names.first().cloned().unwrap_or_default();
    let mut ref_order = ref_names.clone();
    if ref_order.len() > 1 {
        let base = ref_order.remove(0);
        ref_order.push(base);
    }

    let series: Vec<Option<&crate::metrics::Timeseries>> = parsed_by_ref
        .iter()
        .map(|(_, p)| match p {
            Some(ParsedMetric::Timeseries(ts)) => Some(ts),
            _ => None,
        })
        .collect();

    let max_len = series
        .iter()
        .filter_map(|s| s.map(|ts| ts.points.len()))
        .max()
        .unwrap_or(0)
        .max(2);

    let aligned = crate::metrics::build_resampled_multi(&series, max_len, true, false);

    let color_scale = ref_color_scale(&ref_order, &base_ref);

    columns
        .iter()
        .enumerate()
        .map(|(idx, col)| {
            let mut data_points = Vec::new();
            let mut tooltip_rows = Vec::new();
            let mut x_labels = Vec::new();

            for (time_label, aligned_points) in &aligned {
                let x_full = time_label.clone();
                let x_tick = compact_timedelta_label(&x_full);
                x_labels.push(x_tick.clone());
                let mut row = serde_json::Map::new();
                row.insert("x".to_string(), json!(x_full));
                row.insert("x_tick".to_string(), json!(x_tick.clone()));

                for (r_idx, ref_name) in ref_names.iter().enumerate() {
                    let value_opt = aligned_points
                        .get(r_idx)
                        .and_then(|p| *p)
                        .and_then(|p| p.values.get(col))
                        .and_then(MetricValue::as_f64);
                    row.insert(ref_name.clone(), json!(value_opt));

                    if let Some(value) = value_opt {
                        data_points.push(json!({
                            "x": x_full,
                            "x_tick": x_tick,
                            "ref": ref_name,
                            "value": value,
                            "is_base": ref_name == &base_ref
                        }));
                    }
                }
                tooltip_rows.push(Value::Object(row));
            }

            if data_points.is_empty() {
                return Chart {
                    title: metric_display_name(title).to_string(),
                    step: step.to_string(),
                    spec: json!({}),
                    summary: None,
                };
            }

            let mut tooltip_fields =
                vec![json!({ "field": "x", "type": "nominal", "title": "Δt" })];
            for ref_name in &ref_names {
                tooltip_fields.push(json!({
                    "field": ref_name,
                    "type": "quantitative",
                    "format": ".6~f"
                }));
            }

            let y_vals: Vec<f64> = data_points
                .iter()
                .filter_map(|v| v.get("value").and_then(|x| x.as_f64()))
                .collect();
            let (y_min, y_max) = if let (Some(a), Some(b)) = (
                y_vals.iter().cloned().reduce(f64::min),
                y_vals.iter().cloned().reduce(f64::max),
            ) {
                if (a - b).abs() < f64::EPSILON {
                    (a - 1.0, b + 1.0)
                } else {
                    (a, b)
                }
            } else {
                (0.0, 1.0)
            };

            let hover_zones: Vec<Value> = tooltip_rows
                .iter()
                .map(|row| {
                    let mut z = row.as_object().cloned().unwrap_or_default();
                    z.insert("y0".to_string(), json!(y_min));
                    z.insert("y1".to_string(), json!(y_max));
                    Value::Object(z)
                })
                .collect();

            let max_tick_labels = 12usize;
            let tick_stride = x_labels.len().div_ceil(max_tick_labels);
            let mut tick_values: Vec<String> = x_labels
                .iter()
                .enumerate()
                .filter(|(i, _)| tick_stride <= 1 || i % tick_stride == 0)
                .map(|(_, v)| v.clone())
                .collect();
            if let Some(last) = x_labels.last() {
                if tick_values.last() != Some(last) {
                    tick_values.push(last.clone());
                }
            }
            tick_values.dedup();
            let x_axis = json!({
                "labelOverlap": true,
                "labelAngle": 0,
                "grid": true,
                "values": tick_values
            });

            let chart_title = metric_display_name(title).to_string();
            let mut spec: Value =
                serde_json::from_str(TMPL_TIMESERIES).expect("timeseries template is valid JSON");
            spec["title"]["text"] = json!(chart_title);
            spec["width"] = json!(BASE_SVG_WIDTH);
            spec["data"]["values"] = json!(data_points);
            spec["layer"][0]["encoding"]["x"]["sort"] = json!(x_labels);
            spec["layer"][0]["encoding"]["x"]["axis"] = x_axis;
            spec["layer"][0]["encoding"]["y"]["title"] = json!(col);
            spec["layer"][0]["encoding"]["color"]["sort"] = json!(ref_order);
            spec["layer"][0]["encoding"]["color"]["scale"] = color_scale.clone();
            spec["layer"][1]["data"]["values"] = json!(hover_zones);
            spec["layer"][1]["encoding"]["x"]["sort"] = json!(x_labels);
            spec["layer"][1]["encoding"]["tooltip"] = json!(tooltip_fields);

            Chart {
                title: chart_title,
                step: step.to_string(),
                spec,
                summary: if idx == columns.len() - 1 {
                    Some(summary.clone())
                } else {
                    None
                },
            }
        })
        .filter(|c| c.spec.as_object().map(|o| !o.is_empty()).unwrap_or(true))
        .collect()
}

/// Build a structured summary table as a 2D JSON array.
/// First row is headers ["", ref0, ref1, ...], subsequent rows are data.
fn build_timeseries_summary(parsed_by_ref: &[(String, Option<ParsedMetric>)]) -> Value {
    #[derive(Clone)]
    struct Meta {
        points: Option<i64>,
        start_us: Option<i128>,
        end_us: Option<i128>,
        duration_us: Option<i128>,
        points_text: String,
        start_text: String,
        end_text: String,
        duration_text: String,
    }

    let metas: Vec<Meta> = parsed_by_ref
        .iter()
        .map(|(_, p)| match p {
            Some(ParsedMetric::Timeseries(ts)) => {
                let s = summarize_timeseries(ts);
                let start_us = ts
                    .points
                    .first()
                    .and_then(|pt| parse_timestamp(&pt.timestamp));
                let end_us = ts
                    .points
                    .last()
                    .and_then(|pt| parse_timestamp(&pt.timestamp));
                let duration_us = match (start_us, end_us) {
                    (Some(a), Some(b)) => Some(b - a),
                    _ => None,
                };
                Meta {
                    points: Some(ts.points.len() as i64),
                    start_us,
                    end_us,
                    duration_us,
                    points_text: s.points,
                    start_text: s.start,
                    end_text: s.end,
                    duration_text: s.duration,
                }
            }
            _ => Meta {
                points: None,
                start_us: None,
                end_us: None,
                duration_us: None,
                points_text: "—".into(),
                start_text: "—".into(),
                end_text: "—".into(),
                duration_text: "—".into(),
            },
        })
        .collect();

    let mut table: Vec<Vec<String>> = Vec::new();
    let mut header = vec![String::new()];
    if let Some((base, _)) = parsed_by_ref.first() {
        header.push(base.clone());
    }
    for (i, (name, _)) in parsed_by_ref.iter().enumerate().skip(1) {
        header.push(name.clone());
        header.push(format!("{}.Δ", parsed_by_ref[i].0));
    }
    table.push(header);

    let base = metas.first().cloned().unwrap_or(Meta {
        points: None,
        start_us: None,
        end_us: None,
        duration_us: None,
        points_text: "—".into(),
        start_text: "—".into(),
        end_text: "—".into(),
        duration_text: "—".into(),
    });

    let mut push_row =
        |label: &str, get_text: fn(&Meta) -> String, get_delta: fn(&Meta, &Meta) -> String| {
            let mut row = vec![label.to_string(), get_text(&base)];
            for m in metas.iter().skip(1) {
                row.push(get_text(m));
                row.push(get_delta(&base, m));
            }
            table.push(row);
        };

    push_row(
        "points",
        |m| m.points_text.clone(),
        |b, c| match (b.points, c.points) {
            (Some(x), Some(y)) => format!("{:+}", y - x),
            _ => "—".into(),
        },
    );
    push_row(
        "start",
        |m| m.start_text.clone(),
        |b, c| match (b.start_us, c.start_us) {
            (Some(x), Some(y)) => format_timedelta(y - x),
            _ => "—".into(),
        },
    );
    push_row(
        "end",
        |m| m.end_text.clone(),
        |b, c| match (b.end_us, c.end_us) {
            (Some(x), Some(y)) => format_timedelta(y - x),
            _ => "—".into(),
        },
    );
    push_row(
        "duration",
        |m| m.duration_text.clone(),
        |b, c| match (b.duration_us, c.duration_us) {
            (Some(x), Some(y)) => format_timedelta(y - x),
            _ => "—".into(),
        },
    );

    json!(table)
}

// ============================================================================
// Flat — horizontal bar chart with delta labels
// ============================================================================

fn flat_charts(
    step: &str,
    title: &str,
    parsed_by_ref: &[(String, Option<ParsedMetric>)],
) -> Vec<Chart> {
    let mut keys = IndexSet::new();
    for (_, parsed) in parsed_by_ref {
        if let Some(ParsedMetric::Flat(metrics)) = parsed {
            for key in metrics.keys() {
                keys.insert(key.clone());
            }
        }
    }

    let numeric_keys: Vec<&String> = keys
        .iter()
        .filter(|key| {
            parsed_by_ref.iter().any(|(_, parsed)| {
                matches!(parsed, Some(ParsedMetric::Flat(m)) if m.get(*key).and_then(MetricValue::as_f64).is_some())
            })
        })
        .collect();

    if numeric_keys.is_empty() {
        return vec![];
    }

    let base_flat = match parsed_by_ref.first().and_then(|(_, p)| p.as_ref()) {
        Some(ParsedMetric::Flat(m)) => Some(m),
        _ => None,
    };
    let base_ref_name = &parsed_by_ref[0].0;
    let mut ref_order: Vec<String> = parsed_by_ref.iter().map(|(r, _)| r.clone()).collect();
    if ref_order.len() > 1 {
        let base = ref_order.remove(0);
        ref_order.push(base);
    }
    let color_scale = ref_color_scale(&ref_order, base_ref_name);

    let mut panels = Vec::new();
    for key in &numeric_keys {
        let base_mv = base_flat.and_then(|m| m.get(*key));

        // Build data points with pre-computed labels and inside/outside flags.
        // Label formatting and threshold computation happen here because
        // Vega-Lite's expression language cannot do magnitude-adaptive number
        // formatting or cross-row aggregates for label positioning.
        let mut rows: Vec<(String, f64, String)> = Vec::new();
        for (ref_name, parsed) in parsed_by_ref {
            if let Some(ParsedMetric::Flat(metrics)) = parsed {
                if let Some(mv) = metrics.get(*key) {
                    let Some(val) = mv.as_f64() else { continue };
                    let delta = match base_mv {
                        Some(bv) if ref_name != base_ref_name => format_metric_delta(bv, mv),
                        _ => String::new(),
                    };
                    let value_text = format_number_smart(val);
                    let label = if delta.is_empty() {
                        value_text
                    } else {
                        format!("{value_text} ({delta})")
                    };
                    rows.push((ref_name.clone(), val, label));
                }
            }
        }

        let max_val = rows
            .iter()
            .map(|(_, v, _)| *v)
            .fold(f64::NEG_INFINITY, f64::max);
        let threshold = if max_val.is_finite() && max_val > 0.0 {
            max_val * 0.5
        } else {
            f64::INFINITY
        };

        let data_points: Vec<Value> = rows
            .into_iter()
            .map(|(ref_name, val, label)| {
                json!({
                    "ref": ref_name,
                    "value": val,
                    "label": label,
                    "inside": val >= threshold,
                    "is_base": ref_name == *base_ref_name,
                })
            })
            .collect();

        let mut panel: Value =
            serde_json::from_str(TMPL_FLAT).expect("flat template is valid JSON");
        panel["title"] = json!({ "text": key, "anchor": "middle" });
        panel["data"]["values"] = json!(data_points);
        panel["height"] = json!(flat_panel_height(
            panel["data"]["values"]
                .as_array()
                .map(|a| a.len())
                .unwrap_or(1)
        ));
        let ref_order_json = json!(ref_order.clone());
        panel["layer"][0]["encoding"]["y"]["sort"] = ref_order_json.clone();
        panel["layer"][1]["encoding"]["y"]["sort"] = ref_order_json.clone();
        panel["layer"][2]["encoding"]["y"]["sort"] = ref_order_json.clone();
        panel["layer"][0]["encoding"]["color"] = json!({
            "field": "ref",
            "type": "nominal",
            "title": null,
            "sort": ref_order_json,
            "scale": color_scale,
            "legend": { "orient": "bottom" }
        });
        panels.push(panel);
    }

    let mut spec: Value =
        serde_json::from_str(TMPL_FLAT_GRID).expect("flat grid template is valid JSON");
    spec["title"]["text"] = json!(metric_display_name(title));
    spec["columns"] = json!(3usize);
    spec["concat"] = json!(panels);

    vec![Chart {
        title: metric_display_name(title).to_string(),
        step: step.to_string(),
        spec,
        summary: None,
    }]
}

// ============================================================================
// Histogram — row-faceted per ref, shared x-axis, 0 for missing bins
// ============================================================================

fn histogram_charts(
    step: &str,
    title: &str,
    parsed_by_ref: &[(String, Option<ParsedMetric>)],
) -> Vec<Chart> {
    let mut columns = IndexSet::new();
    for (_, parsed) in parsed_by_ref {
        if let Some(ParsedMetric::Histogram(hist)) = parsed {
            for bin in &hist.bins {
                for key in bin.values.keys() {
                    columns.insert(key.clone());
                }
            }
        }
    }
    columns.sort();

    let mut all_bins_set = IndexSet::new();
    for (_, parsed) in parsed_by_ref {
        if let Some(ParsedMetric::Histogram(hist)) = parsed {
            for bin in &hist.bins {
                all_bins_set.insert(bin.label.display());
            }
        }
    }
    let mut all_bins: Vec<String> = all_bins_set.into_iter().collect();
    sort_hist_bins(&mut all_bins);

    let ref_names: Vec<String> = parsed_by_ref.iter().map(|(r, _)| r.clone()).collect();

    columns
        .iter()
        .map(|col| {
            let mut data_points = Vec::new();
            let mut by_bin: IndexMap<String, IndexMap<String, f64>> = IndexMap::new();

            for (ref_name, parsed) in parsed_by_ref {
                let hist_bins: IndexMap<String, f64> = match parsed {
                    Some(ParsedMetric::Histogram(hist)) => hist
                        .bins
                        .iter()
                        .filter_map(|bin| {
                            bin.values
                                .get(col)
                                .and_then(MetricValue::as_f64)
                                .map(|v| (bin.label.display(), v))
                        })
                        .collect(),
                    _ => IndexMap::new(),
                };

                for bin_label in &all_bins {
                    let value = hist_bins.get(bin_label).copied().unwrap_or(0.0);
                    data_points.push(json!({
                        "bin": bin_label,
                        "ref": ref_name,
                        "value": value,
                    }));
                    by_bin
                        .entry(bin_label.clone())
                        .or_default()
                        .insert(ref_name.clone(), value);
                }
            }

            if data_points.is_empty() {
                return Chart {
                    title: metric_display_name(title).to_string(),
                    step: step.to_string(),
                    spec: json!({}),
                    summary: None,
                };
            }


            // Enrich each row with all-ref values so any hovered bar can show cross-ref tooltip.
            let tooltip_keys: Vec<String> = ref_names.clone();
            let base_ref = ref_names.first().cloned().unwrap_or_default();
            let mut ref_order = ref_names.clone();
            if ref_order.len() > 1 {
                let base = ref_order.remove(0);
                ref_order.push(base);
            }
            let color_scale = ref_color_scale(&ref_order, &base_ref);

            let max_val = data_points
                .iter()
                .filter_map(|v| v.get("value").and_then(|x| x.as_f64()))
                .fold(0.0f64, f64::max);
            let threshold = if max_val > 0.0 { max_val * 0.5 } else { f64::INFINITY };
            let show_labels = all_bins.len() <= 25;

            let enriched_points: Vec<Value> = data_points
                .into_iter()
                .map(|row| {
                    let mut obj = row.as_object().cloned().unwrap_or_default();
                    let bin = obj.get("bin").and_then(|b| b.as_str()).unwrap_or("");
                    let vals = by_bin.get(bin).cloned().unwrap_or_default();
                    for key in &tooltip_keys {
                        obj.insert(key.clone(), json!(vals.get(key).copied()));
                    }
                    let is_base = obj
                        .get("ref")
                        .and_then(|r| r.as_str())
                        .map(|r| r == base_ref)
                        .unwrap_or(false);
                    let value = obj.get("value").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    obj.insert("is_base".to_string(), json!(is_base));
                    obj.insert("inside".to_string(), json!(value >= threshold));
                    obj.insert("nonzero".to_string(), json!(value > 0.0));
                    obj.insert("label".to_string(), json!(format_number_smart(value)));
                    Value::Object(obj)
                })
                .collect();

            // Vertical concatenation (one row per ref), shared x-axis (base last).
            let rows: Vec<Value> = ref_order
                .iter()
                .enumerate()
                .map(|(idx, ref_name)| {
                    let mut tooltip = vec![json!({ "field": "bin", "type": "ordinal" })];
                    for r in &tooltip_keys {
                        tooltip.push(json!({ "field": r, "type": "quantitative", "format": ".6~f" }));
                    }

                    let mut row_spec: Value = serde_json::from_str(TMPL_HISTOGRAM_ROW)
                        .expect("histogram row template is valid JSON");
                    row_spec["data"]["values"] = json!(enriched_points);
                    row_spec["transform"] = json!([{ "filter": format!("datum.ref === '{}'", ref_name) }]);
                    row_spec["title"]["text"] = json!(ref_name);
                    row_spec["layer"][0]["encoding"]["x"]["title"] =
                        json!(if idx + 1 == ref_order.len() { "Bin" } else { "" });
                    row_spec["layer"][0]["encoding"]["x"]["sort"] = json!(all_bins);
                    row_spec["layer"][0]["encoding"]["x"]["axis"]["labels"] =
                        json!(idx + 1 == ref_order.len());
                    row_spec["layer"][0]["encoding"]["y"]["title"] = json!(col);
                    row_spec["layer"][0]["encoding"]["color"]["sort"] = json!(ref_order);
                    row_spec["layer"][0]["encoding"]["color"]["scale"] = color_scale.clone();
                    row_spec["layer"][0]["encoding"]["tooltip"] = json!(tooltip);

                    if show_labels {
                        let inside_layer = json!({
                            "transform": [{ "filter": "datum.inside && datum.nonzero" }],
                            "mark": { "type": "text", "baseline": "top", "dy": 4, "fill": "#fff", "fontSize": 12 },
                            "encoding": {
                                "x": { "field": "bin", "type": "ordinal", "sort": all_bins },
                                "y": { "field": "value", "type": "quantitative" },
                                "text": { "field": "label", "type": "nominal" }
                            }
                        });
                        let outside_layer = json!({
                            "transform": [{ "filter": "!datum.inside && datum.nonzero" }],
                            "mark": { "type": "text", "baseline": "bottom", "dy": -2, "fill": "#000", "fontSize": 12 },
                            "encoding": {
                                "x": { "field": "bin", "type": "ordinal", "sort": all_bins },
                                "y": { "field": "value", "type": "quantitative" },
                                "text": { "field": "label", "type": "nominal" }
                            }
                        });
                        row_spec["layer"]
                            .as_array_mut()
                            .expect("histogram row template layer is array")
                            .extend([inside_layer, outside_layer]);
                    }

                    row_spec
                })
                .collect();

            let chart_title = metric_display_name(title).to_string();
            let mut spec: Value =
                serde_json::from_str(TMPL_HISTOGRAM).expect("histogram template is valid JSON");
            spec["title"]["text"] = json!(chart_title);
            spec["vconcat"] = json!(rows);

            Chart {
                title: chart_title,
                step: step.to_string(),
                spec,
                summary: None,
            }
        })
        .filter(|c| c.spec.as_object().map(|o| !o.is_empty()).unwrap_or(true))
        .collect()
}

// ============================================================================
// HTML rendering
// ============================================================================

/// Serialize charts into the sections JSON consumed by the HTML template.
fn sections_json(charts: &[Chart]) -> String {
    let sections = group_into_sections(charts);
    serde_json::to_string(&sections).unwrap_or_else(|_| "[]".to_string())
}

/// Render a self-contained HTML page.
///
/// `project_name` is used as the page title (typically the directory name).
/// `mermaid_dag` is the raw mermaid code (without fences) to embed.
/// `live_js_filename` enables live polling if set.
pub fn render_html(
    charts: &[Chart],
    project_name: &str,
    mermaid_dag: Option<&str>,
    live_js_filename: Option<&str>,
) -> String {
    let badge = match live_js_filename {
        Some(_) => {
            r#"<span class="bg-red-600 text-white text-xs font-semibold px-2 py-0.5 rounded-full animate-pulse" id="live-badge">● LIVE</span>"#
        }
        None => "",
    };

    let poll_script = match live_js_filename {
        Some(name) => TMPL_POLL_JS.replace("{{JS_FILENAME}}", name),
        None => String::new(),
    };

    let dag_html = match mermaid_dag {
        Some(code) => format!(
            r##"<div class="mb-8"><h2 class="font-light text-xl text-gray-500 mt-7 mb-3">Pipeline DAG</h2><div class="bg-white rounded-lg p-5 mb-4 shadow-sm overflow-hidden"><div class="flex justify-center"><pre id="dag-mermaid" class="mermaid inline-block">{code}</pre></div><div class="flex flex-wrap justify-center gap-x-4 gap-y-1 mt-4 text-xs text-gray-500">{}</div></div></div>"##,
            dag_legend_html()
        ),
        None => String::new(),
    };

    TMPL_HTML
        .replace("{{PAGE_TITLE}}", project_name)
        .replace("{{BADGE}}", badge)
        .replace("{{SECTIONS_JSON}}", &sections_json(charts))
        .replace("{{POLL_SCRIPT}}", &poll_script)
        .replace("{{DAG_HTML}}", &dag_html)
}

/// Render the companion JS data file for live mode.
///
/// `status` is `None` while running, `Some("done")` or `Some("failed")` when finished.
pub fn render_data_js(
    charts: &[Chart],
    version: u64,
    status: Option<&str>,
    mermaid_dag: Option<&str>,
) -> String {
    let status_js = match status {
        Some(s) => format!("window.RVC_STATUS = {s:?};\n"),
        None => String::new(),
    };
    let dag_js = match mermaid_dag {
        Some(code) => format!("window.RVC_MERMAID_DAG = {code:?};\n"),
        None => String::new(),
    };

    format!(
        "window.RVC_VERSION = {};\nwindow.RVC_SECTIONS = {};\n{}{}",
        version,
        sections_json(charts),
        status_js,
        dag_js
    )
}

/// Build inline HTML for the DAG status colour legend.
///
/// Each entry is a small coloured dot followed by the category label,
/// using the same Dark2-derived palette as the Mermaid node styles.
fn dag_legend_html() -> String {
    let items: &[(&str, &str, &str)] = &[
        // (stroke colour, fill colour, label)
        ("#66a61e", "#e8f5e1", "Up to date"),
        ("#1b9e77", "#dff5ee", "Frozen"),
        ("#e6ab02", "#fdf4d3", "New step"),
        ("#7570b3", "#eae9f5", "Always run"),
        ("#d95f02", "#fde6d3", "Inputs changed"),
        ("#666666", "#ececec", "Upstream changed"),
        ("#e7298a", "#fce0ef", "Outputs changed"),
    ];

    items
        .iter()
        .map(|(stroke, fill, label)| {
            format!(
                r#"<span class="inline-flex items-center gap-1"><span style="display:inline-block;width:10px;height:10px;border-radius:3px;border:2px solid {stroke};background:{fill}"></span>{label}</span>"#
            )
        })
        .collect::<Vec<_>>()
        .join("")
}

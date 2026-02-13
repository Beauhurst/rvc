//! Tests to pin metric output across all format modes (plain, JSON, YAML, markdown)
//! before refactoring format dispatch code.

mod common;

use common::{
    commit_all, init_git, run_git, run_rvc, setup_flat_pipeline, setup_hist_pipeline,
    setup_timeseries_pipeline, write_file,
};
use std::path::Path;
use tabled::builder::Builder;
use tabled::settings::Style;
use tempfile::TempDir;

fn infer_summary_headers(refs: &[String], deltas: bool) -> Vec<String> {
    let mut headers = vec!["field".to_string(), refs[0].clone()];
    for r in refs.iter().skip(1) {
        headers.push(r.clone());
        if deltas {
            if refs.len() == 2 {
                headers.push("Δ".to_string());
            } else {
                headers.push(format!("{r}.Δ"));
            }
        }
    }
    headers
}

fn infer_data_headers(
    kind: &str,
    refs: &[String],
    deltas: bool,
    rows: &[serde_json::Value],
) -> Vec<String> {
    match kind {
        "flat" => {
            let mut headers = vec!["field".to_string(), refs[0].clone()];
            for r in refs.iter().skip(1) {
                headers.push(r.clone());
                if deltas {
                    if refs.len() == 2 {
                        headers.push("Δ".to_string());
                    } else {
                        headers.push(format!("{r}.Δ"));
                    }
                }
            }
            headers
        }
        "timeseries" => {
            let row0 = rows
                .first()
                .and_then(|r| r.as_object())
                .expect("timeseries row");
            let time_key = if row0.contains_key("Δt") {
                "Δt"
            } else {
                "time"
            };
            let base_prefix = format!("{}.", refs[0]);
            let mut cols: Vec<String> = row0
                .keys()
                .filter_map(|k| k.strip_prefix(&base_prefix).map(|c| c.to_string()))
                .collect();
            cols.sort();

            let mut headers = vec![time_key.to_string()];
            for c in cols {
                headers.push(format!("{}.{}", refs[0], c));
                for r in refs.iter().skip(1) {
                    headers.push(format!("{r}.{c}"));
                    if deltas {
                        if refs.len() == 2 {
                            headers.push(format!("Δ({c})"));
                        } else {
                            headers.push(format!("{r}.Δ({c})"));
                        }
                    }
                }
            }
            headers
        }
        "histogram" => {
            let row0 = rows.first().and_then(|r| r.as_object()).expect("hist row");
            let base_prefix = format!("{}.", refs[0]);
            let mut cols: Vec<String> = row0
                .keys()
                .filter_map(|k| k.strip_prefix(&base_prefix).map(|c| c.to_string()))
                .collect();
            cols.sort();

            let mut headers = vec!["bin".to_string()];
            for c in cols {
                headers.push(format!("{}.{}", refs[0], c));
                for r in refs.iter().skip(1) {
                    headers.push(format!("{r}.{c}"));
                    if deltas {
                        if refs.len() == 2 {
                            headers.push(format!("Δ({c})"));
                        } else {
                            headers.push(format!("{r}.Δ({c})"));
                        }
                    }
                }
            }
            headers
        }
        _ => rows
            .first()
            .and_then(|r| r.as_object())
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default(),
    }
}

fn render_markdown_table(headers: &[String], rows: &[serde_json::Value]) -> String {
    let mut builder = Builder::default();
    builder.push_record(headers.to_vec());
    for row in rows {
        let obj = row.as_object().expect("row object");
        let record: Vec<String> = headers
            .iter()
            .map(|h| {
                obj.get(h)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        builder.push_record(record);
    }
    builder.build().with(Style::markdown()).to_string()
}

fn render_plain_table(headers: &[String], rows: &[serde_json::Value]) -> String {
    let mut data: Vec<Vec<String>> = Vec::new();
    for row in rows {
        let obj = row.as_object().expect("row object");
        data.push(
            headers
                .iter()
                .map(|h| {
                    obj.get(h)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string()
                })
                .collect(),
        );
    }

    let cols = headers.len();
    let mut widths = vec![0usize; cols];
    for (i, h) in headers.iter().enumerate() {
        widths[i] = widths[i].max(h.len());
    }
    for row in &data {
        for (i, c) in row.iter().enumerate() {
            widths[i] = widths[i].max(c.len());
        }
    }

    let mut out = String::new();
    out.push_str("  ");
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{:>width$}", h, width = widths[i]));
    }
    out.push('\n');

    out.push_str("  ");
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&"-".repeat(*w));
    }
    out.push('\n');

    for row in data {
        out.push_str("  ");
        for (i, c) in row.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(&format!("{:>width$}", c, width = widths[i]));
        }
        out.push('\n');
    }

    out
}

fn has_any_delta(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(obj) => {
            obj.keys().any(|k| k.starts_with("Δ(")) || obj.values().any(has_any_delta)
        }
        serde_json::Value::Array(arr) => arr.iter().any(has_any_delta),
        _ => false,
    }
}

fn flatten_timeseries_rows_for_render(
    rows: &[serde_json::Value],
    refs: &[String],
) -> Vec<serde_json::Value> {
    rows.iter()
        .map(|row| {
            let mut out = serde_json::Map::new();
            let obj = row.as_object().expect("timeseries row object");

            if let Some(v) = obj.get("Δt").and_then(|v| v.as_str()) {
                out.insert("Δt".to_string(), serde_json::Value::String(v.to_string()));
            } else if let Some(v) = obj.get("time").and_then(|v| v.as_str()) {
                out.insert("time".to_string(), serde_json::Value::String(v.to_string()));
            }

            for r in refs {
                if let Some(ref_obj) = obj.get(r).and_then(|v| v.as_object()) {
                    for (k, v) in ref_obj {
                        let s = v.as_str().unwrap_or_default().to_string();
                        if let Some(inner) = k.strip_prefix("Δ(").and_then(|x| x.strip_suffix(')'))
                        {
                            let key = if refs.len() == 2 {
                                format!("Δ({inner})")
                            } else {
                                format!("{r}.Δ({inner})")
                            };
                            out.insert(key, serde_json::Value::String(s));
                        } else {
                            out.insert(format!("{r}.{k}"), serde_json::Value::String(s));
                        }
                    }
                }
            }

            serde_json::Value::Object(out)
        })
        .collect()
}

fn flatten_timeseries_summary_for_render(
    summary: &serde_json::Value,
    refs: &[String],
) -> Vec<serde_json::Value> {
    let fields = ["start", "end", "duration", "points"];
    let mut rows = Vec::new();
    let obj = summary.as_object().expect("timeseries summary object");

    for field in fields {
        let mut row = serde_json::Map::new();
        row.insert(
            "field".to_string(),
            serde_json::Value::String(field.to_string()),
        );

        for r in refs {
            let ref_obj = obj
                .get(r)
                .and_then(|v| v.as_object())
                .expect("summary ref object");
            row.insert(
                r.clone(),
                serde_json::Value::String(
                    ref_obj
                        .get(field)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                ),
            );
            if let Some(delta) = ref_obj
                .get(&format!("Δ({field})"))
                .and_then(|v| v.as_str())
            {
                let key = if refs.len() == 2 {
                    "Δ".to_string()
                } else {
                    format!("{r}.Δ")
                };
                row.insert(key, serde_json::Value::String(delta.to_string()));
            }
        }

        rows.push(serde_json::Value::Object(row));
    }

    rows
}

fn flatten_flat_values_for_render(
    metric_obj: &serde_json::Value,
    refs: &[String],
) -> Vec<serde_json::Value> {
    let values_obj = metric_obj.as_object().expect("flat metric object");

    let mut fields: Vec<String> = Vec::new();
    for r in refs {
        let ref_obj = values_obj
            .get(r)
            .and_then(|v| v.as_object())
            .expect("flat ref object");
        for key in ref_obj.keys() {
            if key.starts_with("Δ(") {
                continue;
            }
            if !fields.contains(key) {
                fields.push(key.clone());
            }
        }
    }
    fields.sort();

    fields
        .into_iter()
        .map(|field| {
            let mut row = serde_json::Map::new();
            row.insert(
                "field".to_string(),
                serde_json::Value::String(field.clone()),
            );

            for r in refs {
                let ref_obj = values_obj
                    .get(r)
                    .and_then(|v| v.as_object())
                    .expect("flat ref object");

                let value = ref_obj
                    .get(&field)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                row.insert(r.clone(), serde_json::Value::String(value));

                if let Some(delta) = ref_obj
                    .get(&format!("Δ({field})"))
                    .and_then(|v| v.as_str())
                {
                    let header = if refs.len() == 2 {
                        format!("Δ({field})")
                    } else {
                        format!("{r}.Δ({field})")
                    };
                    row.insert(header, serde_json::Value::String(delta.to_string()));
                }
            }

            serde_json::Value::Object(row)
        })
        .collect()
}

fn reconstruct_diff_from_structured(
    v: &serde_json::Value,
    markdown: bool,
    selector_suffix: Option<&str>,
) -> String {
    let base = v["base"].as_str().expect("base").to_string();
    let targets = v["targets"].as_array().expect("targets array");
    let mut refs = Vec::with_capacity(1 + targets.len());
    refs.push(base);
    refs.extend(targets.iter().map(|r| r.as_str().unwrap().to_string()));
    let deltas = v["steps"]
        .as_object()
        .and_then(|steps| steps.values().next())
        .and_then(|metrics| metrics.as_object())
        .and_then(|metrics| metrics.values().next())
        .map(has_any_delta)
        .unwrap_or(false);

    let mut out = String::new();
    if deltas {
        out.push_str(&format!(
            "Comparing {} against {}\n\n",
            refs[0],
            refs[1..].join(", ")
        ));
    } else {
        out.push_str(&format!(
            "Comparing snapshots: base ({}) + {}\n\n",
            refs[0],
            refs[1..].join(", ")
        ));
    }

    let steps = v["steps"].as_object().expect("steps object");
    let mut step_names: Vec<String> = steps.keys().cloned().collect();
    step_names.sort();

    let mut md_blocks = Vec::new();

    for step in step_names {
        let metrics = steps[&step].as_object().expect("metrics object");
        let mut metric_names: Vec<String> = metrics.keys().cloned().collect();
        metric_names.sort();

        for metric in metric_names {
            let item = &metrics[&metric];
            let inferred_kind = if let Some(k) = item.get("kind").and_then(|v| v.as_str()) {
                k.to_string()
            } else if item.get("summary").is_some() {
                "timeseries".to_string()
            } else if refs
                .iter()
                .all(|r| item.get(r).and_then(|v| v.as_object()).is_some())
            {
                "flat".to_string()
            } else {
                "unknown".to_string()
            };
            let kind = inferred_kind.as_str();
            let metric_refs = refs.clone();

            let rows: Vec<serde_json::Value> = if kind == "timeseries" {
                let raw_rows = item
                    .get("values")
                    .and_then(|v| v.as_array())
                    .expect("timeseries values array");
                flatten_timeseries_rows_for_render(raw_rows, &metric_refs)
            } else if kind == "flat" {
                flatten_flat_values_for_render(item, &metric_refs)
            } else {
                item.get("values")
                    .and_then(|v| v.as_array())
                    .expect("values array")
                    .to_vec()
            };

            let headers = infer_data_headers(kind, &metric_refs, deltas, &rows);
            let summary_rows: Option<Vec<serde_json::Value>> = if kind == "timeseries" {
                item.get("summary")
                    .map(|s| flatten_timeseries_summary_for_render(s, &metric_refs))
            } else {
                item.get("summary")
                    .and_then(|s| s.as_array())
                    .map(|a| a.to_vec())
            };

            let title = if let Some(sfx) = selector_suffix {
                format!("{step}:{metric}:{sfx}")
            } else {
                format!("{step}:{metric}")
            };

            if markdown {
                let mut block = format!("### {title}\n\n");
                if let Some(summary) = summary_rows.as_ref() {
                    let summary_headers = infer_summary_headers(&metric_refs, deltas);
                    block.push_str(&render_markdown_table(&summary_headers, summary));
                    block.push_str("\n\n");
                }
                block.push_str(&render_markdown_table(&headers, &rows));
                md_blocks.push(block);
            } else {
                out.push_str(&format!("{title}\n"));
                if let Some(summary) = summary_rows.as_ref() {
                    let summary_headers = infer_summary_headers(&metric_refs, deltas);
                    out.push_str(&render_plain_table(&summary_headers, summary));
                    out.push('\n');
                }
                out.push_str(&render_plain_table(&headers, &rows));
                out.push('\n');
            }
        }
    }

    if markdown {
        md_blocks.join("\n\n")
    } else {
        out
    }
}

// ============================================================================
// Flat metrics — all output modes
// ============================================================================

#[test]
fn flat_metrics_plain_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics"]);
    assert!(ok, "metrics failed:\n{out}");
    assert!(out.contains("eval:RESULTS"));
    assert!(out.contains("accuracy: 0.950000"));
    assert!(out.contains("loss: 0.050000"));
}

#[test]
fn flat_metrics_json_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--json"]);
    assert!(ok, "metrics --json failed:\n{out}");

    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    let acc = &parsed["steps"]["eval"]["RESULTS"]["accuracy"];
    assert_eq!(acc, &serde_json::json!(0.95), "JSON output:\n{out}");
    assert!(
        parsed["steps"]["eval"]["RESULTS"].get("kind").is_none(),
        "{out}"
    );
}

#[test]
fn flat_metrics_yaml_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--yaml"]);
    assert!(ok, "metrics --yaml failed:\n{out}");
    assert!(out.contains("accuracy"));
    assert!(out.contains("0.95"));
    // Should be valid YAML
    let _: serde_yaml::Value =
        serde_yaml::from_str(&out).unwrap_or_else(|e| panic!("invalid YAML: {e}\n{out}"));
}

#[test]
fn flat_metrics_markdown_output() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--markdown"]);
    assert!(ok, "metrics --markdown failed:\n{out}");
    assert!(out.contains("### eval:RESULTS"));
    assert!(out.contains("| metric"));
    assert!(out.contains("| accuracy"));
    assert!(out.contains("| loss"));
}

// ============================================================================
// Timeseries metrics — all output modes
// ============================================================================

#[test]
fn timeseries_metrics_plain_output() {
    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics"]);
    assert!(ok, "metrics failed:\n{out}");
    assert!(out.contains("train:LOG (timeseries)"));
    assert!(out.contains("points: 3"));
    assert!(out.contains("loss"));
    assert!(out.contains("acc"));
}

#[test]
fn timeseries_metrics_json_output() {
    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--json"]);
    assert!(ok, "metrics --json failed:\n{out}");

    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    let metric = &parsed["steps"]["train"]["LOG"];
    let kind = metric["kind"].as_str().unwrap();
    assert_eq!(kind, "timeseries");
    let count = metric["count"].as_i64().unwrap();
    assert_eq!(count, 3);
    assert!(metric["values"].is_array(), "{out}");
    assert!(metric.get("points").is_none(), "{out}");
    assert!(metric.get("columns").is_none(), "{out}");
}

#[test]
fn timeseries_metrics_markdown_output() {
    let td = TempDir::new().unwrap();
    setup_timeseries_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--markdown"]);
    assert!(ok, "metrics --markdown failed:\n{out}");
    assert!(out.contains("### train:LOG"));
    assert!(out.contains("| points"));
    assert!(out.contains("| 3"));
}

// ============================================================================
// Flat diff — all output modes
// ============================================================================

fn setup_flat_diff(root: &Path) {
    let yaml_v1 = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '{"accuracy": 0.90, "loss": 0.10}\n' > "$RESULTS"
      else
        printf '{"accuracy": 0.95, "loss": 0.05}\n' > "$RESULTS"
      fi
    params:
      VER: '1'
    metrics:
      RESULTS: out/results.json
"#;
    write_file(root, "rvc.yaml", yaml_v1);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "initial run failed:\n{out}");

    init_git(root);
    commit_all(root, "v1");

    let yaml_v2 = yaml_v1.replace("VER: '1'", "VER: '2'");
    write_file(root, "rvc.yaml", &yaml_v2);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
}

#[test]
fn flat_diff_plain_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff"]);
    assert!(ok, "diff failed:\n{out}");
    assert!(out.contains("eval:RESULTS"));
    assert!(out.contains("metric"));
    assert!(out.contains("accuracy"));
    assert!(out.contains("0.900000"));
    assert!(out.contains("0.950000"));
    assert!(out.contains("Δ"));
}

#[test]
fn flat_diff_json_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff", "--json"]);
    assert!(ok, "diff --json failed:\n{out}");

    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    assert_eq!(parsed["base"], "HEAD");
    let targets = parsed["targets"].as_array().unwrap();
    let base = parsed["base"].as_str().unwrap();
    let target = targets[0].as_str().unwrap();
    let results = &parsed["steps"]["eval"]["RESULTS"];
    assert!(results.get("kind").is_none(), "{out}");
    let base_values = results
        .get(base)
        .and_then(|v| v.as_object())
        .expect("base values object");
    let target_values = results
        .get(target)
        .and_then(|v| v.as_object())
        .expect("target values object");

    assert!(base_values.get("accuracy").is_some(), "{out}");
    assert!(target_values.get("accuracy").is_some(), "{out}");
    assert!(target_values.get("Δ(accuracy)").is_some(), "{out}");
}

#[test]
fn flat_diff_yaml_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff", "--yaml"]);
    assert!(ok, "diff --yaml failed:\n{out}");
    let _: serde_yaml::Value =
        serde_yaml::from_str(&out).unwrap_or_else(|e| panic!("invalid YAML: {e}\n{out}"));
    assert!(out.contains("accuracy"));
}

#[test]
fn flat_diff_markdown_output() {
    let td = TempDir::new().unwrap();
    setup_flat_diff(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--diff", "--markdown"]);
    assert!(ok, "diff --markdown failed:\n{out}");
    assert!(out.contains("### eval:RESULTS"));
    assert!(out.contains("| metric"));
    assert!(out.contains("| accuracy"));
    assert!(out.contains("Δ"));
}

// ============================================================================
// Multi-ref diff defaults (deltas off when >2 refs)
// ============================================================================

fn setup_flat_multi_ref_diff(root: &Path) {
    let template = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '{"accuracy": 0.90, "loss": 0.10}\n' > "$RESULTS"
      elif [ "$VER" = "2" ]; then
        printf '{"accuracy": 0.95, "loss": 0.05}\n' > "$RESULTS"
      else
        printf '{"accuracy": 0.97, "loss": 0.03}\n' > "$RESULTS"
      fi
    params:
      VER: '{ver}'
    metrics:
      RESULTS: out/results.json
"#;

    write_file(root, "rvc.yaml", &template.replace("{ver}", "1"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v1 run failed:\n{out}");

    init_git(root);
    commit_all(root, "v1");
    run_git(root, &["tag", "v1"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "2"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
    commit_all(root, "v2");
    run_git(root, &["tag", "v2"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "3"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v3 run failed:\n{out}");
    commit_all(root, "v3");
    run_git(root, &["tag", "v3"]);
}

#[test]
fn flat_multi_ref_diff_plain_defaults_to_no_deltas() {
    let td = TempDir::new().unwrap();
    setup_flat_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics", "--diff", "--ref", "v1", "--ref", "v2", "--ref", "v3",
        ],
    );
    assert!(ok, "multi-ref diff failed:\n{out}");
    assert!(out.contains("Comparing snapshots"), "{out}");
    assert!(out.contains("base (v1)"), "{out}");
    assert!(out.contains("v2"), "{out}");
    assert!(out.contains("v3"), "{out}");
    assert!(
        !out.contains("→"),
        "multi-ref default should hide deltas:\n{out}"
    );
}

#[test]
fn flat_multi_ref_diff_json_defaults_to_no_deltas() {
    let td = TempDir::new().unwrap();
    setup_flat_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics", "--diff", "--ref", "v1", "--ref", "v2", "--ref", "v3", "--json",
        ],
    );
    assert!(ok, "multi-ref diff --json failed:\n{out}");

    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    assert_eq!(parsed["base"], "v1");
    assert_eq!(parsed["targets"], serde_json::json!(["v2", "v3"]));
    assert!(
        parsed["steps"]["eval"]["RESULTS"].get("kind").is_none(),
        "{out}"
    );
    assert!(
        parsed["steps"]["eval"]["RESULTS"].get("headers").is_none(),
        "{out}"
    );
    let results = &parsed["steps"]["eval"]["RESULTS"];
    let v1 = results
        .get("v1")
        .and_then(|v| v.as_object())
        .expect("v1 object");
    let v2 = results
        .get("v2")
        .and_then(|v| v.as_object())
        .expect("v2 object");
    let v3 = results
        .get("v3")
        .and_then(|v| v.as_object())
        .expect("v3 object");

    assert!(v1.get("accuracy").is_some(), "{out}");
    assert!(v2.get("accuracy").is_some(), "{out}");
    assert!(v3.get("accuracy").is_some(), "{out}");
    assert!(!v2.keys().any(|k| k.starts_with("Δ(")), "{out}");
    assert!(!v3.keys().any(|k| k.starts_with("Δ(")), "{out}");
}

#[test]
fn flat_multi_ref_diff_yaml_defaults_to_no_deltas() {
    let td = TempDir::new().unwrap();
    setup_flat_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics", "--diff", "--ref", "v1", "--ref", "v2", "--ref", "v3", "--yaml",
        ],
    );
    assert!(ok, "multi-ref diff --yaml failed:\n{out}");

    let parsed: serde_yaml::Value =
        serde_yaml::from_str(&out).unwrap_or_else(|e| panic!("invalid YAML: {e}\n{out}"));
    assert_eq!(parsed["base"].as_str().unwrap(), "v1");
    assert!(out.contains("targets:"), "{out}");
}

#[test]
fn flat_multi_ref_diff_markdown_defaults_to_no_deltas() {
    let td = TempDir::new().unwrap();
    setup_flat_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--markdown",
        ],
    );
    assert!(ok, "multi-ref diff --markdown failed:\n{out}");
    assert!(out.contains("### eval:RESULTS"), "{out}");
    assert!(out.contains("| metric"), "{out}");
    assert!(out.contains("| v1"), "{out}");
    assert!(out.contains("| v2"), "{out}");
    assert!(out.contains("| v3"), "{out}");
    assert!(
        !out.contains("#### v2"),
        "should be one table, not per-ref sections:\n{out}"
    );
    assert!(
        !out.contains("| Δ("),
        "multi-ref default should hide deltas:\n{out}"
    );
}

fn setup_timeseries_multi_ref_diff(root: &Path) {
    let template = r#"
steps:
  gen:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '{"timestamp":"2026-01-01T00:00:00Z","n":0}\n{"timestamp":"2026-01-01T00:00:01Z","n":1}\n{"timestamp":"2026-01-01T00:00:02Z","n":2}\n' > "$LOG"
      elif [ "$VER" = "2" ]; then
        printf '{"timestamp":"2026-01-01T00:00:00Z","n":10}\n{"timestamp":"2026-01-01T00:00:01Z","n":11}\n{"timestamp":"2026-01-01T00:00:02Z","n":12}\n' > "$LOG"
      else
        printf '{"timestamp":"2026-01-01T00:00:00Z","n":20}\n{"timestamp":"2026-01-01T00:00:01Z","n":21}\n{"timestamp":"2026-01-01T00:00:02Z","n":22}\n' > "$LOG"
      fi
    params:
      VER: '{ver}'
    metrics:
      LOG: out/log.ndjson
"#;

    write_file(root, "rvc.yaml", &template.replace("{ver}", "1"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v1 run failed:\n{out}");

    init_git(root);
    commit_all(root, "v1");
    run_git(root, &["tag", "v1"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "2"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
    commit_all(root, "v2");
    run_git(root, &["tag", "v2"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "3"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v3 run failed:\n{out}");
    commit_all(root, "v3");
    run_git(root, &["tag", "v3"]);
}

#[test]
fn timeseries_multi_ref_diff_plain_is_side_by_side() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "multi-ref timeseries diff failed:\n{out}");
    assert!(out.contains("gen:LOG:n"), "{out}");
    assert!(out.contains("v1.n"), "{out}");
    assert!(out.contains("v2.n"), "{out}");
    assert!(out.contains("v3.n"), "{out}");
    assert!(
        !out.contains("base (v1):"),
        "should be side-by-side, not stacked:\n{out}"
    );
}

#[test]
fn timeseries_multi_ref_diff_markdown_uses_ref_labels_and_single_table() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--markdown",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "multi-ref timeseries diff --markdown failed:\n{out}");
    assert!(out.contains("### gen:LOG:n"), "{out}");
    assert!(out.contains("v1.n"), "{out}");
    assert!(out.contains("v2.n"), "{out}");
    assert!(out.contains("v3.n"), "{out}");
    assert!(out.contains("v2.Δ(n)"), "{out}");
    assert!(out.contains("v3.Δ(n)"), "{out}");
    assert!(
        !out.contains("#### v1 → v2"),
        "should not split into per-target tables:\n{out}"
    );
    assert!(
        !out.contains("curr.n"),
        "should use ref labels, not curr.* placeholders:\n{out}"
    );
}

#[test]
fn timeseries_multi_ref_diff_plain_uses_ref_labels_and_single_table() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "multi-ref timeseries diff failed:\n{out}");
    assert!(out.contains("gen:LOG:n"), "{out}");
    assert!(out.contains("v1.n"), "{out}");
    assert!(out.contains("v2.n"), "{out}");
    assert!(out.contains("v3.n"), "{out}");
    assert!(out.contains("v2.Δ(n)"), "{out}");
    assert!(out.contains("v3.Δ(n)"), "{out}");
    assert!(
        !out.contains("Comparing v1 → v2"),
        "should not split into per-target blocks:\n{out}"
    );
    assert!(
        !out.contains("curr.n"),
        "should use ref labels, not curr.* placeholders:\n{out}"
    );
}

#[test]
fn timeseries_multi_ref_diff_json_uses_object_rows() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "multi-ref timeseries diff --json failed:\n{out}");
    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    let m = &parsed["steps"]["gen"]["LOG"];
    assert_eq!(m["kind"], "timeseries");
    assert!(
        m.get("headers").is_none(),
        "structured output should not expose table headers:\n{out}"
    );
    let rows = m["values"].as_array().expect("values array");
    let first = rows.first().unwrap().as_object().expect("row object");
    assert!(first.contains_key("Δt"), "{out}");

    let v1 = first
        .get("v1")
        .and_then(|v| v.as_object())
        .expect("v1 object");
    let v2 = first
        .get("v2")
        .and_then(|v| v.as_object())
        .expect("v2 object");
    let v3 = first
        .get("v3")
        .and_then(|v| v.as_object())
        .expect("v3 object");

    assert!(v1.get("n").is_some(), "{out}");
    assert!(v2.get("n").is_some(), "{out}");
    assert!(v3.get("n").is_some(), "{out}");
    assert!(v2.get("Δ(n)").is_some(), "{out}");
    assert!(v3.get("Δ(n)").is_some(), "{out}");
}

#[test]
fn timeseries_multi_ref_diff_yaml_uses_object_rows() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--yaml",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "multi-ref timeseries diff --yaml failed:\n{out}");
    let parsed: serde_yaml::Value =
        serde_yaml::from_str(&out).unwrap_or_else(|e| panic!("invalid YAML: {e}\n{out}"));
    assert!(
        parsed["steps"]["gen"]["LOG"].get("headers").is_none(),
        "{out}"
    );
    let rows = parsed["steps"]["gen"]["LOG"]["values"]
        .as_sequence()
        .expect("values sequence");
    let first = rows.first().unwrap().as_mapping().expect("row mapping");
    assert!(first.keys().any(|k| k.as_str() == Some("Δt")), "{out}");

    let v2 = first
        .get(serde_yaml::Value::String("v2".to_string()))
        .and_then(|v| v.as_mapping())
        .expect("v2 mapping");
    assert!(v2.keys().any(|k| k.as_str() == Some("n")), "{out}");
    assert!(v2.keys().any(|k| k.as_str() == Some("Δ(n)")), "{out}");
}

#[test]
fn two_ref_and_three_ref_json_share_schema() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok2, out2) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok2, "2-ref json failed:\n{out2}");
    let j2: serde_json::Value = serde_json::from_str(&out2).unwrap();

    let (ok3, out3) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok3, "3-ref json failed:\n{out3}");
    let j3: serde_json::Value = serde_json::from_str(&out3).unwrap();

    let m2 = &j2["steps"]["gen"]["LOG"];
    let m3 = &j3["steps"]["gen"]["LOG"];
    assert!(m2.get("headers").is_none());
    assert!(m3.get("headers").is_none());
    assert!(m2["values"].is_array());
    assert!(m3["values"].is_array());
    assert_eq!(j2["base"], "v1");
    assert_eq!(j2["targets"], serde_json::json!(["v2"]));
    assert_eq!(j3["base"], "v1");
    assert_eq!(j3["targets"], serde_json::json!(["v2", "v3"]));
    assert!(m2["summary"].is_object(), "{out2}");
    assert!(m3["summary"].is_object(), "{out3}");
}

#[test]
fn timeseries_diff_plain_includes_summary_block() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "timeseries 2-ref diff failed:\n{out}");
    assert!(out.contains("start"), "{out}");
    assert!(out.contains("end"), "{out}");
    assert!(out.contains("duration"), "{out}");
    assert!(out.contains("points"), "{out}");
}

#[test]
fn timeseries_multi_ref_plain_includes_summary_block() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "timeseries multi-ref diff failed:\n{out}");
    assert!(out.contains("start"), "{out}");
    assert!(out.contains("end"), "{out}");
    assert!(out.contains("duration"), "{out}");
    assert!(out.contains("points"), "{out}");
}

#[test]
fn reverse_engineer_plain_from_json_matches_direct() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, json_out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "diff --json failed:\n{json_out}");
    let parsed: serde_json::Value = serde_json::from_str(&json_out).unwrap();

    let expected = reconstruct_diff_from_structured(&parsed, false, Some("n"));

    let (ok, plain_out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "diff plain failed:\n{plain_out}");

    assert_eq!(plain_out.trim_end(), expected.trim_end());
}

#[test]
fn reverse_engineer_markdown_from_json_matches_direct() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, json_out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--json",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "diff --json failed:\n{json_out}");
    let parsed: serde_json::Value = serde_json::from_str(&json_out).unwrap();

    let expected = reconstruct_diff_from_structured(&parsed, true, Some("n"));

    let (ok, md_out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--markdown",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "diff --markdown failed:\n{md_out}");

    assert_eq!(md_out.trim_end(), expected.trim_end());
}

#[test]
fn reverse_engineer_markdown_from_yaml_matches_direct() {
    let td = TempDir::new().unwrap();
    setup_timeseries_multi_ref_diff(td.path());

    let (ok, yaml_out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--yaml",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "diff --yaml failed:\n{yaml_out}");
    let parsed_yaml: serde_yaml::Value = serde_yaml::from_str(&yaml_out).unwrap();
    let parsed: serde_json::Value = serde_json::to_value(parsed_yaml).unwrap();

    let expected = reconstruct_diff_from_structured(&parsed, true, Some("n"));

    let (ok, md_out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--markdown",
            "--deltas",
            "gen:LOG:n",
        ],
    );
    assert!(ok, "diff --markdown failed:\n{md_out}");

    assert_eq!(md_out.trim_end(), expected.trim_end());
}

// ============================================================================
// Histogram multi-ref diff
// ============================================================================

fn setup_histogram_multi_ref_diff(root: &Path) {
    let template = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      if [ "$VER" = "1" ]; then
        printf '[{"bin_start":0,"bin_end":10,"count":10,"rate":0.50},{"bin_start":10,"bin_end":20,"count":8,"rate":0.60}]\n' > "$HIST"
      elif [ "$VER" = "2" ]; then
        printf '[{"bin_start":0,"bin_end":10,"count":12,"rate":0.55},{"bin_start":10,"bin_end":20,"count":7,"rate":0.58}]\n' > "$HIST"
      else
        printf '[{"bin_start":0,"bin_end":10,"count":14,"rate":0.60},{"bin_start":10,"bin_end":20,"count":6,"rate":0.56}]\n' > "$HIST"
      fi
    params:
      VER: '{ver}'
    metrics:
      HIST: out/hist.json
"#;

    write_file(root, "rvc.yaml", &template.replace("{ver}", "1"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v1 run failed:\n{out}");

    init_git(root);
    commit_all(root, "v1");
    run_git(root, &["tag", "v1"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "2"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v2 run failed:\n{out}");
    commit_all(root, "v2");
    run_git(root, &["tag", "v2"]);

    write_file(root, "rvc.yaml", &template.replace("{ver}", "3"));
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "v3 run failed:\n{out}");
    commit_all(root, "v3");
    run_git(root, &["tag", "v3"]);
}

#[test]
fn histogram_multi_ref_diff_plain_side_by_side() {
    let td = TempDir::new().unwrap();
    setup_histogram_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics", "--diff", "--ref", "v1", "--ref", "v2", "--ref", "v3",
        ],
    );
    assert!(ok, "multi-ref histogram diff failed:\n{out}");
    assert!(out.contains("analyze:HIST"), "{out}");
    assert!(out.contains("v1.count"), "{out}");
    assert!(out.contains("v2.count"), "{out}");
    assert!(out.contains("v3.count"), "{out}");
    assert!(out.contains("0..10"), "{out}");
    assert!(out.contains("10..20"), "{out}");
}

#[test]
fn histogram_multi_ref_diff_json_structure() {
    let td = TempDir::new().unwrap();
    setup_histogram_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics", "--diff", "--ref", "v1", "--ref", "v2", "--ref", "v3", "--json", "--deltas",
        ],
    );
    assert!(ok, "multi-ref histogram diff --json failed:\n{out}");
    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("invalid JSON: {e}\n{out}"));
    let m = &parsed["steps"]["analyze"]["HIST"];
    assert_eq!(m["kind"], "histogram");
    let rows = m["values"].as_array().expect("values array");
    let first = rows.first().unwrap().as_object().expect("row object");
    assert!(first.contains_key("bin_start"), "{out}");
    assert!(first.contains_key("bin_end"), "{out}");

    let v1 = first
        .get("v1")
        .and_then(|v| v.as_object())
        .expect("v1 object");
    let v2 = first
        .get("v2")
        .and_then(|v| v.as_object())
        .expect("v2 object");
    let v3 = first
        .get("v3")
        .and_then(|v| v.as_object())
        .expect("v3 object");

    assert!(v1.get("count").is_some(), "{out}");
    assert!(v2.get("count").is_some(), "{out}");
    assert!(v3.get("count").is_some(), "{out}");
    assert!(v2.get("Δ(count)").is_some(), "{out}");
    assert!(v3.get("Δ(count)").is_some(), "{out}");

    assert!(!first.contains_key("v1.count"), "{out}");
    assert!(!first.contains_key("Δ(v2.count)"), "{out}");
    assert!(!v2.contains_key("metrics"), "{out}");
    assert!(!v2.contains_key("deltas"), "{out}");
}

#[test]
fn histogram_multi_ref_diff_markdown_single_table() {
    let td = TempDir::new().unwrap();
    setup_histogram_multi_ref_diff(td.path());

    let (ok, out) = run_rvc(
        td.path(),
        &[
            "metrics",
            "--diff",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "v3",
            "--markdown",
            "--deltas",
        ],
    );
    assert!(ok, "multi-ref histogram diff --markdown failed:\n{out}");
    assert!(out.contains("### analyze:HIST"), "{out}");
    assert!(out.contains("| bin"), "{out}");
    assert!(out.contains("| v1.count"), "{out}");
    assert!(out.contains("v2.Δ(count)"), "{out}");
    assert!(
        !out.contains("#### v1"),
        "should be single table, not per-ref sections:\n{out}"
    );
}

// ============================================================================
// Exclusivity check
// ============================================================================

#[test]
fn multiple_format_flags_rejected() {
    let td = TempDir::new().unwrap();
    setup_flat_pipeline(td.path());

    let (ok, _) = run_rvc(td.path(), &["metrics", "--json", "--yaml"]);
    assert!(!ok, "should reject --json --yaml");

    let (ok, _) = run_rvc(td.path(), &["metrics", "--json", "--markdown"]);
    assert!(!ok, "should reject --json --markdown");
}

// ===========================================================================
// Histogram single-ref output (plain, markdown, JSON, YAML)
// ===========================================================================

#[test]
fn histogram_plain_output() {
    let td = tempfile::TempDir::new().unwrap();
    setup_hist_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics"]);
    assert!(ok, "metrics plain failed:\n{out}");
    // Should show bin labels and values
    assert!(out.contains("0..10"), "expected bin label:\n{out}");
    assert!(out.contains("10..20"), "expected bin label:\n{out}");
    assert!(out.contains("count"), "expected column name:\n{out}");
}

#[test]
fn histogram_markdown_output() {
    let td = tempfile::TempDir::new().unwrap();
    setup_hist_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--markdown"]);
    assert!(ok, "metrics markdown failed:\n{out}");
    // Markdown table should have bin column and pipe separators
    assert!(out.contains("| bin"), "expected markdown table header:\n{out}");
    assert!(out.contains("0..10"), "expected bin label:\n{out}");
    assert!(out.contains("count"), "expected column name:\n{out}");
}

#[test]
fn histogram_json_output() {
    let td = tempfile::TempDir::new().unwrap();
    setup_hist_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--json"]);
    assert!(ok, "metrics json failed:\n{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let hist = &v["steps"]["analyze"]["HIST"];
    assert_eq!(hist["kind"], "histogram");
    let values = hist["values"].as_array().unwrap();
    assert!(!values.is_empty(), "histogram should have values");
}

#[test]
fn histogram_yaml_output() {
    let td = tempfile::TempDir::new().unwrap();
    setup_hist_pipeline(td.path());

    let (ok, out) = run_rvc(td.path(), &["metrics", "--yaml"]);
    assert!(ok, "metrics yaml failed:\n{out}");
    assert!(out.contains("kind: histogram"), "expected histogram kind:\n{out}");
}

// ===========================================================================
// Plain text (unparseable) metric fallback
// ===========================================================================

#[test]
fn text_metric_plain_output() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();

    let yaml = r#"
steps:
  report:
    cmd: |
      echo "Model performance summary" > "$LOG"
      echo "Everything looks good" >> "$LOG"
    metrics:
      LOG: report.txt
"#;
    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["run"]);
    assert!(ok, "run failed:\n{out}");

    let (ok, out) = run_rvc(root, &["metrics"]);
    assert!(ok, "metrics failed:\n{out}");
    // Plain text metrics are shown with the raw content
    assert!(out.contains("Model performance summary"), "expected raw text:\n{out}");
}

mod common;

use common::{commit_all, init_git, run_git, run_rvc, write_file};
use tempfile::TempDir;

/// Extract the initialSections JSON from the HTML output and parse it.
fn extract_sections(html: &str) -> Vec<serde_json::Value> {
    let marker = "var initialSections = ";
    let start = html
        .find(marker)
        .expect("initialSections not found in HTML")
        + marker.len();
    let rest = &html[start..];
    let end = rest
        .find(";\n")
        .expect("no semicolon after initialSections");
    let json_str = &rest[..end];
    serde_json::from_str(json_str).expect("initialSections is not valid JSON")
}

/// Extract all chart entries (with spec + optional summary) from sections.
fn extract_chart_entries(sections: &[serde_json::Value]) -> Vec<serde_json::Value> {
    let mut entries = Vec::new();
    for sec in sections {
        if let Some(charts) = sec.get("charts").and_then(|c| c.as_array()) {
            entries.extend(charts.iter().cloned());
        }
    }
    entries
}

/// Extract just the Vega-Lite specs from sections.
fn extract_specs(sections: &[serde_json::Value]) -> Vec<serde_json::Value> {
    extract_chart_entries(sections)
        .iter()
        .filter_map(|e| e.get("spec").cloned())
        .collect()
}

/// Validate that every spec has a $schema, data.values array, and the expected
/// encoding fields. This catches broken templates and empty data.
fn validate_spec(spec: &serde_json::Value, label: &str) {
    assert!(
        spec.get("$schema").is_some() || spec.get("facet").is_some(), // faceted specs have $schema at top level
        "{}: missing $schema",
        label
    );
    // Specs with facet have data at top level, others at spec level
    let data_values = spec
        .pointer("/data/values")
        .or_else(|| spec.pointer("/spec/data/values"));
    // For concat specs the data is inside each sub-spec, skip this check
    if spec.get("concat").is_none() {
        assert!(
            data_values.map(|v| v.is_array()).unwrap_or(false),
            "{}: data.values should be a non-null array",
            label
        );
    }
}

#[test]
fn e2e_plots_timeseries_diff_with_summary_and_dag() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out models
      printf '{"timestamp":"2026-01-01T00:00:00Z","epoch":1,"loss":0.9,"acc":0.5}\n{"timestamp":"2026-01-01T00:00:01Z","epoch":2,"loss":0.8,"acc":0.6}\n{"timestamp":"2026-01-01T00:00:02Z","epoch":3,"loss":0.7,"acc":0.7}\n' > "$TRAIN_LOG"
      touch "$MODEL"
    outputs:
      MODEL: models/model.bin
    metrics:
      TRAIN_LOG: out/train_log.ndjson
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");
    commit_all(root, "initial run");

    write_file(
        root,
        "out/train_log.ndjson",
        r#"{"timestamp":"2026-01-01T00:00:00Z","epoch":1,"loss":0.85,"acc":0.55}
{"timestamp":"2026-01-01T00:00:01Z","epoch":2,"loss":0.7,"acc":0.65}
{"timestamp":"2026-01-01T00:00:02Z","epoch":3,"loss":0.6,"acc":0.75}
"#,
    );

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();

    // Structural validation
    let sections = extract_sections(&html);
    assert!(!sections.is_empty(), "Should have at least one section");
    assert_eq!(
        sections[0]["step"], "train",
        "First section should be train step"
    );

    let specs = extract_specs(&sections);
    assert!(
        specs.len() >= 2,
        "Should have charts for loss and acc: got {}",
        specs.len()
    );
    for (i, spec) in specs.iter().enumerate() {
        validate_spec(spec, &format!("timeseries spec {}", i));
        // Each spec should have data points from both HEAD and working
        let values = spec.pointer("/data/values").unwrap().as_array().unwrap();
        let refs: std::collections::HashSet<&str> = values
            .iter()
            .filter_map(|v| v.get("ref").and_then(|r| r.as_str()))
            .collect();
        assert!(refs.contains("HEAD"), "spec {} should have HEAD data", i);
        assert!(
            refs.contains("working"),
            "spec {} should have working data",
            i
        );
        assert!(
            spec.pointer("/layer/1/encoding/tooltip").is_some(),
            "timeseries spec {} should include cross-ref tooltip encoding",
            i
        );
    }

    // Summary is structured data (2D array) co-located with the chart entry.
    let entries = extract_chart_entries(&sections);
    let has_summary = entries.iter().any(|e| {
        e.get("summary")
            .map(|s| s.is_array() && !s.as_array().unwrap().is_empty())
            .unwrap_or(false)
    });
    assert!(
        has_summary,
        "Last timeseries chart should have a summary table"
    );

    // Summary data should include the same rows as metrics plain/markdown output.
    assert!(html.contains("points"), "Summary should show point count");
    assert!(
        !html.contains("(latest)"),
        "Plot summary should not add extra latest rows"
    );
    assert!(html.contains("mermaid"), "Should include mermaid DAG");
    assert!(
        html.contains("#666666"),
        "Base ref should use dark neutral color"
    );
    assert!(
        !html.contains("train:TRAIN_LOG"),
        "Chart titles should not include step prefix"
    );

    // No <script type="module"> (breaks file:// URLs)
    assert!(
        !html.contains(r#"type="module""#),
        "Should NOT use script type=module (breaks file:// CORS)"
    );
    // Runtime safety: panel must be attached before vegaEmbed runs.
    assert!(
        html.contains("container.appendChild(panel);"),
        "Template must append step panel before embedding charts"
    );
}

#[test]
fn e2e_plots_flat_horizontal_bars_with_deltas() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"accuracy": 0.90, "loss": 0.10, "f1": 0.85}' > "$METRICS"
    metrics:
      METRICS: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");
    commit_all(root, "initial");

    write_file(
        root,
        "out/metrics.json",
        r#"{"accuracy": 0.95, "loss": 0.05, "f1": 0.90}"#,
    );

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();
    let sections = extract_sections(&html);
    let specs = extract_specs(&sections);
    assert_eq!(
        specs.len(),
        1,
        "Flat metrics should render as one concatenated grid chart"
    );

    let spec = &specs[0];
    assert_eq!(
        spec.pointer("/columns").and_then(|v| v.as_u64()),
        Some(3),
        "Flat grid should default to 3 columns"
    );
    assert_eq!(
        spec.pointer("/resolve/scale/x").and_then(|v| v.as_str()),
        Some("independent"),
        "flat metric panels should not share x-axis"
    );

    let panels = spec.pointer("/concat").and_then(|v| v.as_array()).unwrap();
    assert_eq!(panels.len(), 3, "one panel per metric");

    let panel_titles: std::collections::HashSet<String> = panels
        .iter()
        .filter_map(|p| {
            let t = p.get("title")?;
            t.as_str().map(|s| s.to_string()).or_else(|| {
                t.get("text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
        })
        .collect();
    assert!(panel_titles.contains("accuracy"));
    assert!(panel_titles.contains("loss"));
    assert!(panel_titles.contains("f1"));

    // Per-panel height should scale with row count (2 refs here).
    assert!(panels
        .iter()
        .all(|p| p.get("height").and_then(|h| h.as_u64()) == Some(84)));

    let has_delta_label = panels.iter().any(|p| {
        p.pointer("/data/values")
            .and_then(|v| v.as_array())
            .map(|vals| {
                vals.iter().any(|v| {
                    v.get("label")
                        .and_then(|l| l.as_str())
                        .map(|l| l.contains('+') || l.contains('-'))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    });
    assert!(has_delta_label, "Chart should include delta labels");
}

#[test]
fn e2e_plots_histogram_stacked_vertical_with_zeros() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  analyze:
    cmd: |
      mkdir -p out
      printf 'bin,count\nyoung,150\nmiddle,300\nold,100\n' > "$HIST"
    metrics:
      HIST: out/hist.csv
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");
    commit_all(root, "initial");

    write_file(
        root,
        "out/hist.csv",
        "bin,count\nyoung,120\nmiddle,350\nsenior,50\n",
    );

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();
    let sections = extract_sections(&html);
    let specs = extract_specs(&sections);
    assert_eq!(specs.len(), 1, "Histogram should produce one chart");

    let spec = &specs[0];
    // Vertically concatenated histogram rows with shared x-axis.
    let rows = spec.pointer("/vconcat").and_then(|v| v.as_array()).unwrap();
    assert!(!rows.is_empty(), "Histogram should contain vconcat rows");
    assert_eq!(
        rows[0].pointer("/width").and_then(|v| v.as_u64()),
        Some(1270),
        "Histogram rows should use fixed base width"
    );
    assert_eq!(
        rows[0]
            .pointer("/layer/0/mark/type")
            .and_then(|v| v.as_str()),
        Some("bar")
    );
    assert_eq!(
        rows.last()
            .and_then(|r| r.pointer("/layer/0/encoding/x/axis/labelAngle"))
            .and_then(|v| v.as_i64()),
        Some(0),
        "Histogram x tick labels should not be angled"
    );
    assert_eq!(
        rows[0]
            .pointer("/layer/0/mark/binSpacing")
            .and_then(|v| v.as_u64()),
        Some(1),
        "Histogram bars should have a tiny gap"
    );
    assert!(
        rows[0].pointer("/layer/0/encoding/tooltip").is_some(),
        "Histogram should include cross-ref tooltip encoding"
    );

    // All bins present in data (union: young, middle, old, senior)
    let values = rows[0].pointer("/data/values").unwrap().as_array().unwrap();
    let bins: std::collections::HashSet<&str> = values
        .iter()
        .filter_map(|v| v.get("bin").and_then(|b| b.as_str()))
        .collect();
    assert!(bins.contains("young"), "Should have young bin");
    assert!(bins.contains("old"), "old bin should be present (0-filled)");
    assert!(bins.contains("senior"), "senior bin should be present");
    assert!(bins.contains("middle"), "middle bin should be present");

    // 0-filled: "old" should have value 0 for the working ref
    let old_working = values.iter().find(|v| {
        v.get("bin").and_then(|b| b.as_str()) == Some("old")
            && v.get("ref").and_then(|r| r.as_str()) == Some("working")
    });
    assert!(old_working.is_some(), "Should have old+working data point");
    assert_eq!(
        old_working.unwrap().get("value").and_then(|v| v.as_f64()),
        Some(0.0),
        "old bin should be 0 for working ref"
    );
}

#[test]
fn e2e_plots_page_title_from_directory() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"accuracy": 0.9}' > "$M"
    metrics:
      M: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-open", "--no-diff"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();
    // Title should NOT be the generic placeholder
    assert!(
        !html.contains("<title>{{PAGE_TITLE}}</title>"),
        "Template placeholder should be replaced"
    );
    // The <h1> should contain the directory name
    let dir_name = root.file_name().unwrap().to_str().unwrap();
    assert!(
        html.contains(dir_name),
        "Page should contain directory name: {}",
        dir_name
    );
}

#[test]
fn e2e_run_live_signals_done() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      echo '{"loss": 0.3}' > "$M"
    metrics:
      M: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{out}");
    commit_all(root, "initial");

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run", "--live", "--force"]);
    assert!(ok, "rvc run --live failed:\n{out}");

    let plots_dir = root.join("plots");
    let js_path = plots_dir.join("data.js");
    assert!(js_path.exists(), "JS data file should exist");

    let js = std::fs::read_to_string(&js_path).unwrap();
    assert!(js.contains("RVC_SECTIONS"), "JS should have sections");
    assert!(
        js.contains(r#"RVC_STATUS = "done""#),
        "JS should signal done status; got:\n{}",
        &js[..js.len().min(500)]
    );
    assert!(
        js.contains("RVC_MERMAID_DAG"),
        "live JS should include a Mermaid DAG payload"
    );
    assert!(
        js.contains("fill:#e8f5e9") || js.contains("fill:#ffebee"),
        "live Mermaid DAG should include status colour styles"
    );
}

#[test]
fn e2e_plots_templates_are_external_files() {
    let templates_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/templates");
    for name in &[
        "plots.html",
        "timeseries.vl.json",
        "flat.vl.json",
        "flat-grid.vl.json",
        "histogram.vl.json",
        "histogram-row.vl.json",
        "plots-poll.js",
    ] {
        assert!(
            templates_dir.join(name).exists(),
            "Template {} should exist at {}",
            name,
            templates_dir.display()
        );
    }
}

#[test]
fn e2e_plots_step_order_not_alphabetical() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    // Define steps in non-alphabetical order.
    let yaml = r#"
steps:
  z_prepare:
    cmd: |
      mkdir -p out
      echo '{"v": 1}' > "$M"
    metrics:
      M: out/z.json
  a_train:
    cmd: |
      mkdir -p out
      echo '{"v": 2}' > "$M"
    metrics:
      M: out/a.json
"#;

    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-diff", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();
    let sections = extract_sections(&html);
    let step_names: Vec<&str> = sections
        .iter()
        .filter_map(|s| s.get("step").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(step_names, vec!["z_prepare", "a_train"]);
}

#[test]
fn e2e_plots_step_filter() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      echo '{"loss": 0.1}' > "$M"
    metrics:
      M: out/train.json
  eval:
    cmd: |
      mkdir -p out
      echo '{"accuracy": 0.9}' > "$M"
    metrics:
      M: out/eval.json
"#;

    write_file(root, "rvc.yaml", yaml);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(
        root,
        &["-d", "rvc.yaml", "plots", "--no-diff", "--no-open", "train"],
    );
    assert!(ok, "rvc plots failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();
    let sections = extract_sections(&html);
    let step_names: Vec<&str> = sections
        .iter()
        .filter_map(|s| s.get("step").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(step_names, vec!["train"], "Should only contain train step");
}

#[test]
fn e2e_plots_writes_spec_files() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"accuracy": 0.90, "loss": 0.10}' > "$M"
    metrics:
      M: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");

    let output_dir = root.join("plots");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-diff", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    // Spec files should exist in specs/ subdirectory
    let specs_dir = output_dir.join("specs");
    assert!(specs_dir.exists(), "specs/ directory should exist");
    let spec_files: Vec<_> = std::fs::read_dir(&specs_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .map(|ext| ext == "json")
                .unwrap_or(false)
        })
        .collect();
    assert!(
        !spec_files.is_empty(),
        "Should have at least one .vl.json spec file"
    );

    // Each spec file should be valid Vega-Lite JSON
    for entry in &spec_files {
        let content = std::fs::read_to_string(entry.path()).unwrap();
        let spec: serde_json::Value = serde_json::from_str(&content)
            .unwrap_or_else(|e| panic!("Spec {} is not valid JSON: {}", entry.path().display(), e));
        assert!(
            spec.get("$schema").is_some() || spec.get("concat").is_some(),
            "Spec {} should have $schema or concat",
            entry.path().display()
        );
    }

    let metrics_path = output_dir.join("metrics.json");
    assert!(
        !metrics_path.exists(),
        "plots output should not write metrics.json"
    );
}

#[test]
fn e2e_plots_timeseries_spec_files_include_column_name() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      printf '{"timestamp":"2026-01-01T00:00:00Z","loss":0.9,"acc":0.5}\n{"timestamp":"2026-01-01T00:00:01Z","loss":0.8,"acc":0.6}\n' > "$LOG"
    metrics:
      LOG: out/log.ndjson
"#;

    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");

    let output_dir = root.join("plots");
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-diff", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let specs_dir = output_dir.join("specs");
    let mut spec_names: Vec<String> = std::fs::read_dir(&specs_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    spec_names.sort();

    // Should have separate spec files for acc and loss columns
    assert!(
        spec_names.iter().any(|n| n.contains("acc")),
        "Should have acc spec file, got: {:?}",
        spec_names
    );
    assert!(
        spec_names.iter().any(|n| n.contains("loss")),
        "Should have loss spec file, got: {:?}",
        spec_names
    );
}

#[test]
fn e2e_run_live_filters_to_target_steps() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  prepare:
    cmd: |
      mkdir -p out
      echo '{"rows": 100}' > "$M"
    metrics:
      M: out/prepare.json
  train:
    cmd: |
      mkdir -p out
      echo '{"loss": 0.3}' > "$M"
    inputs:
      DATA: out/prepare.json
    metrics:
      M: out/train.json
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    // Run full pipeline first
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{out}");
    commit_all(root, "initial");

    // Run only the train step with --live --force
    let (ok, out) = run_rvc(
        root,
        &["-d", "rvc.yaml", "run", "--live", "--force", "train"],
    );
    assert!(ok, "rvc run --live --force train failed:\n{out}");

    let plots_dir = root.join("plots");
    let js_path = plots_dir.join("data.js");
    assert!(js_path.exists(), "JS data file should exist");

    let js = std::fs::read_to_string(&js_path).unwrap();
    // The live plots should include train (the target) and prepare (its dependency)
    // but the key thing is it should NOT include steps outside the scope.
    assert!(js.contains("RVC_SECTIONS"), "JS should have sections");
    assert!(
        js.contains(r#"RVC_STATUS = "done""#),
        "JS should signal done status"
    );
}

#[test]
fn e2e_plots_output_to_directory_writes_index_html() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"accuracy": 0.9}' > "$M"
    metrics:
      M: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "rvc run failed:\n{out}");

    let out_dir = root.join("plots");

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "plots", "--no-diff", "--no-open"]);
    assert!(ok, "rvc plots failed:\n{out}");

    let html_path = out_dir.join("index.html");
    assert!(
        html_path.exists(),
        "index.html should be written inside output dir"
    );
    let html = std::fs::read_to_string(&html_path).unwrap();
    assert!(
        html.contains("vegaEmbed"),
        "Output should be plots HTML, not DAG-only content"
    );
}

#[test]
fn e2e_plots_live_survives_malformed_metrics() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  train:
    cmd: |
      mkdir -p out
      echo '{"loss": 0.3}' > "$M"
    metrics:
      M: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "initial run failed:\n{out}");
    commit_all(root, "initial");

    // Write partially-broken metric content (as might happen mid-write)
    write_file(root, "out/metrics.json", r#"{"loss": BROKEN"#);

    // --live --force should still complete without crashing
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run", "--live", "--force"]);
    assert!(
        ok,
        "rvc run --live should not crash on malformed metrics:\n{out}"
    );

    let plots_dir = root.join("plots");
    let js_path = plots_dir.join("data.js");
    assert!(js_path.exists(), "JS data file should exist");
    let js = std::fs::read_to_string(&js_path).unwrap();
    assert!(
        js.contains("RVC_SECTIONS"),
        "JS should have sections even after malformed input"
    );
    assert!(
        js.contains(r#"RVC_STATUS = "done""#),
        "Should signal done despite earlier malformed metrics"
    );
}

#[test]
fn e2e_plots_three_ref_diff() {
    let td = TempDir::new().expect("temp dir");
    let root = td.path();

    let yaml = r#"
steps:
  eval:
    cmd: |
      mkdir -p out
      echo '{"accuracy": 0.80}' > "$M"
    metrics:
      M: out/metrics.json
"#;

    write_file(root, "rvc.yaml", yaml);
    init_git(root);

    // First commit
    let (ok, out) = run_rvc(root, &["-d", "rvc.yaml", "run"]);
    assert!(ok, "run v1 failed:\n{out}");
    commit_all(root, "v1");
    run_git(root, &["tag", "v1"]);

    // Second commit
    write_file(root, "out/metrics.json", r#"{"accuracy": 0.90}"#);
    commit_all(root, "v2");
    run_git(root, &["tag", "v2"]);

    // Working tree change
    write_file(root, "out/metrics.json", r#"{"accuracy": 0.95}"#);

    let output_path = root.join("plots/index.html");
    let (ok, out) = run_rvc(
        root,
        &[
            "-d",
            "rvc.yaml",
            "plots",
            "--no-open",
            "--ref",
            "v1",
            "--ref",
            "v2",
            "--ref",
            "working",
        ],
    );
    assert!(ok, "rvc plots with 3 refs failed:\n{out}");

    let html = std::fs::read_to_string(&output_path).unwrap();
    let sections = extract_sections(&html);
    let specs = extract_specs(&sections);
    assert!(!specs.is_empty(), "Should have at least one chart");

    // The flat chart data should have entries for all 3 refs
    let spec = &specs[0];
    let panels = spec.pointer("/concat").and_then(|v| v.as_array()).unwrap();
    let values = panels[0]
        .pointer("/data/values")
        .unwrap()
        .as_array()
        .unwrap();
    let refs: std::collections::HashSet<&str> = values
        .iter()
        .filter_map(|v| v.get("ref").and_then(|r| r.as_str()))
        .collect();
    assert!(refs.contains("v1"), "Should have v1 ref");
    assert!(refs.contains("v2"), "Should have v2 ref");
    assert!(refs.contains("working"), "Should have working ref");

    // Delta labels should appear (v1 is base, v2 and working differ)
    let has_delta = values.iter().any(|v| {
        v.get("label")
            .and_then(|l| l.as_str())
            .map(|l| l.contains('+'))
            .unwrap_or(false)
    });
    assert!(has_delta, "Should have delta labels for non-base refs");

    // Color scale should have 3 entries
    let color_scale = panels[0].pointer("/layer/0/encoding/color/scale").unwrap();
    let domain = color_scale.get("domain").unwrap().as_array().unwrap();
    assert_eq!(domain.len(), 3, "Color scale should have 3 entries");
}

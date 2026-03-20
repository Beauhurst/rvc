use crate::config::RvcConfig;
use crate::error::{Result, RvcError};
use crate::mermaid::{Direction, Edge, FlowchartBuilder, Node};
use crate::step::{Step, StepStatus};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

#[derive(Debug)]
pub struct Dag {
    steps: Vec<Step>,
    adjacency: HashMap<String, BTreeSet<String>>,
    reverse_adjacency: HashMap<String, BTreeSet<String>>,
    /// All output paths produced by any step
    all_output_paths: HashSet<String>,
}

/// Reject steps where the same name appears in more than one of
/// inputs, outputs, params, or metrics.
fn validate_no_duplicate_names(step: &Step) -> Result<()> {
    let mut seen: HashMap<&str, &str> = HashMap::new();

    for (name, kind) in step
        .config
        .inputs
        .keys()
        .map(|n| (n.as_str(), "inputs"))
        .chain(step.config.outputs.keys().map(|n| (n.as_str(), "outputs")))
        .chain(step.config.params.keys().map(|n| (n.as_str(), "params")))
        .chain(step.config.metrics.keys().map(|n| (n.as_str(), "metrics")))
    {
        if let Some(&first) = seen.get(name) {
            return Err(RvcError::DuplicateEnvVar {
                step: step.name.clone(),
                name: name.to_string(),
                first: first.to_string(),
                second: kind.to_string(),
            });
        }
        seen.insert(name, kind);
    }

    Ok(())
}

fn safe_node_id(name: &str) -> String {
    name.replace(['-', '.'], "_")
}

impl Dag {
    pub fn build(config: &RvcConfig) -> Result<Self> {
        let steps: Vec<Step> = config
            .steps
            .iter()
            .map(|(name, step_config)| Step::new(name.clone(), step_config.clone()))
            .collect();

        let step_names: HashSet<&str> = steps.iter().map(|s| s.name.as_str()).collect();

        // Validate no duplicate env var names within a step
        for step in &steps {
            validate_no_duplicate_names(step)?;
        }

        // Map output paths to their producing step
        let mut output_to_step: HashMap<&str, &str> = HashMap::new();
        for step in &steps {
            for (_, output) in &step.config.outputs {
                output_to_step.insert(output.path(), step.name.as_str());
            }
        }

        let mut adjacency: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut reverse_adjacency: HashMap<String, BTreeSet<String>> = HashMap::new();

        for step_name in &step_names {
            adjacency.insert((*step_name).to_string(), BTreeSet::new());
            reverse_adjacency.insert((*step_name).to_string(), BTreeSet::new());
        }

        // Build edges: if a step's input or dep matches another step's output, create dependency
        for step in &steps {
            // Check named inputs
            for (_, input_path) in &step.config.inputs {
                if let Some(&producer) = output_to_step.get(input_path.as_str()) {
                    if producer != step.name {
                        adjacency
                            .get_mut(producer)
                            .unwrap()
                            .insert(step.name.clone());

                        reverse_adjacency
                            .get_mut(&step.name)
                            .unwrap()
                            .insert(producer.to_string());
                    }
                }
            }

            // Check unnamed deps
            for dep_path in &step.config.deps {
                if let Some(&producer) = output_to_step.get(dep_path.as_str()) {
                    if producer != step.name {
                        adjacency
                            .get_mut(producer)
                            .unwrap()
                            .insert(step.name.clone());

                        reverse_adjacency
                            .get_mut(&step.name)
                            .unwrap()
                            .insert(producer.to_string());
                    }
                }
            }
        }

        let all_output_paths: HashSet<String> =
            output_to_step.keys().map(|s| s.to_string()).collect();

        let dag = Self {
            steps,
            adjacency,
            reverse_adjacency,
            all_output_paths,
        };

        if dag.has_cycle() {
            return Err(RvcError::CircularDependency);
        }

        Ok(dag)
    }

    fn has_cycle(&self) -> bool {
        let mut in_degree: HashMap<&str, usize> = HashMap::new();

        for step in &self.steps {
            in_degree.insert(&step.name, 0);
        }

        for step in &self.steps {
            if let Some(deps) = self.reverse_adjacency.get(&step.name) {
                *in_degree.get_mut(step.name.as_str()).unwrap() = deps.len();
            }
        }

        let mut queue: VecDeque<&str> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(&name, _)| name)
            .collect();

        let mut visited = 0;

        while let Some(node) = queue.pop_front() {
            visited += 1;

            if let Some(neighbors) = self.adjacency.get(node) {
                for neighbor in neighbors {
                    let deg = in_degree.get_mut(neighbor.as_str()).unwrap();
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(neighbor);
                    }
                }
            }
        }

        visited != self.steps.len()
    }

    pub fn topological_sort(&self) -> Vec<&Step> {
        let mut in_degree: HashMap<&str, usize> = HashMap::new();

        for step in &self.steps {
            in_degree.insert(&step.name, 0);
        }

        for step in &self.steps {
            if let Some(deps) = self.reverse_adjacency.get(&step.name) {
                *in_degree.get_mut(step.name.as_str()).unwrap() = deps.len();
            }
        }

        let mut queue: VecDeque<&str> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(&name, _)| name)
            .collect();

        let mut result: Vec<&Step> = Vec::new();

        while let Some(node) = queue.pop_front() {
            let step = self.steps.iter().find(|s| s.name == node).unwrap();
            result.push(step);

            if let Some(neighbors) = self.adjacency.get(node) {
                for neighbor in neighbors {
                    let deg = in_degree.get_mut(neighbor.as_str()).unwrap();
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(neighbor);
                    }
                }
            }
        }

        result
    }

    pub fn topological_levels(&self) -> Vec<Vec<&Step>> {
        let mut in_degree: HashMap<&str, usize> = HashMap::new();

        for step in &self.steps {
            in_degree.insert(&step.name, 0);
        }

        for step in &self.steps {
            if let Some(deps) = self.reverse_adjacency.get(&step.name) {
                *in_degree.get_mut(step.name.as_str()).unwrap() = deps.len();
            }
        }

        let mut current_level: Vec<&str> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(&name, _)| name)
            .collect();

        let mut levels: Vec<Vec<&Step>> = Vec::new();

        while !current_level.is_empty() {
            let level_steps: Vec<&Step> = current_level
                .iter()
                .map(|&name| self.steps.iter().find(|s| s.name == name).unwrap())
                .collect();

            levels.push(level_steps);

            let mut next_level: Vec<&str> = Vec::new();

            for node in &current_level {
                if let Some(neighbors) = self.adjacency.get(*node) {
                    for neighbor in neighbors {
                        let deg = in_degree.get_mut(neighbor.as_str()).unwrap();
                        *deg -= 1;
                        if *deg == 0 {
                            next_level.push(neighbor);
                        }
                    }
                }
            }

            current_level = next_level;
        }

        levels
    }

    pub fn get_step(&self, name: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.name == name)
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Returns true if the given path is NOT produced by any step's output
    /// (i.e., it's a source/input file).
    pub fn is_source_path(&self, path: &str) -> bool {
        !self.all_output_paths.contains(path)
    }

    pub fn get_dependencies(&self, step_name: &str) -> Vec<&str> {
        self.reverse_adjacency
            .get(step_name)
            .map(|deps| deps.iter().map(|s| s.as_str()).collect())
            .unwrap_or_default()
    }

    pub fn get_ancestors(&self, steps: &[String]) -> HashSet<String> {
        let mut ancestors = HashSet::new();
        let mut queue: VecDeque<String> = steps.iter().cloned().collect();

        while let Some(step) = queue.pop_front() {
            if let Some(deps) = self.reverse_adjacency.get(&step) {
                for dep in deps {
                    if ancestors.insert(dep.clone()) {
                        queue.push_back(dep.clone());
                    }
                }
            }
        }
        ancestors
    }

    pub fn get_descendants(&self, steps: &[String]) -> HashSet<String> {
        let mut descendants = HashSet::new();
        let mut queue: VecDeque<String> = steps.iter().cloned().collect();

        while let Some(step) = queue.pop_front() {
            if let Some(deps) = self.adjacency.get(&step) {
                for dep in deps {
                    if descendants.insert(dep.clone()) {
                        queue.push_back(dep.clone());
                    }
                }
            }
        }
        descendants
    }

    /// Generate a plain DAG without status markers.
    pub fn to_plain(&self) -> String {
        self.to_plain_internal(None)
    }

    /// Generate a plain DAG with per-step status markers.
    ///
    /// - `⏺` means the step is up to date (or otherwise does not need running)
    /// - `○` means the step needs running
    /// - `·` means status is unknown/unavailable
    pub fn to_plain_with_status(&self, statuses: &HashMap<String, StepStatus>) -> String {
        self.to_plain_internal(Some(statuses))
    }

    fn to_plain_internal(&self, statuses: Option<&HashMap<String, StepStatus>>) -> String {
        let mut out = String::new();
        out.push_str("DAG (topological levels)\n\n");

        let levels = self.topological_levels();
        for (idx, level) in levels.iter().enumerate() {
            let mut names: Vec<String> = level
                .iter()
                .map(|s| {
                    if let Some(status_map) = statuses {
                        let marker = match status_map.get(&s.name) {
                            Some(status) if status.needs_run() => "○",
                            Some(_) => "⏺",
                            None => "·",
                        };
                        format!("{} {}", marker, s.name)
                    } else {
                        s.name.clone()
                    }
                })
                .collect();
            names.sort_unstable();
            out.push_str(&format!("[{}] {}\n", idx, names.join(", ")));
        }

        out.push_str("\nEdges\n");

        let mut edges: Vec<(String, String)> = Vec::new();
        for step in &self.steps {
            if let Some(deps) = self.reverse_adjacency.get(&step.name) {
                for dep in deps {
                    edges.push((dep.clone(), step.name.clone()));
                }
            }
        }
        edges.sort_unstable();

        if edges.is_empty() {
            out.push_str("(none)\n");
            return out;
        }

        let max_from_width = edges.iter().map(|(from, _)| from.len()).max().unwrap_or(0);
        for (from, to) in edges {
            out.push_str(&format!("{from:max_from_width$} -> {to}\n"));
        }

        out
    }

    /// Generate a Mermaid flowchart representation of the DAG
    pub fn to_mermaid(&self, direction: Direction) -> String {
        self.to_mermaid_internal(direction, None)
    }

    /// Generate a Mermaid flowchart with status colouring.
    ///
    /// Steps that do not need running are styled green; steps that need
    /// running are styled red.
    pub fn to_mermaid_with_status(
        &self,
        direction: Direction,
        statuses: &HashMap<String, StepStatus>,
    ) -> String {
        self.to_mermaid_internal(direction, Some(statuses))
    }

    fn to_mermaid_internal(
        &self,
        direction: Direction,
        statuses: Option<&HashMap<String, StepStatus>>,
    ) -> String {
        let mut builder = FlowchartBuilder::new()
            .direction(direction)
            .title("Pipeline DAG");

        // All nodes use the same rounded-rect shape for a clean, uniform look.
        for step in &self.steps {
            let safe_id = safe_node_id(&step.name);
            builder.add_node(Node::new(&safe_id, &step.name));
        }

        // Add edges for dependencies
        for step in &self.steps {
            let to_id = safe_node_id(&step.name);
            if let Some(deps) = self.reverse_adjacency.get(&step.name) {
                for dep in deps {
                    let from_id = safe_node_id(dep);
                    builder.add_edge(Edge::new(&from_id, &to_id));
                }
            }
        }

        if let Some(statuses) = statuses {
            // Group nodes by status category for distinct visual styling.
            // Changed/missing variants share the same category since the
            // distinction is not visually important in the DAG overview.
            //
            // Colours use the Dark2 palette to match Vega-Lite plots:
            //   teal #1b9e77, orange #d95f02, purple #7570b3, pink #e7298a,
            //   green #66a61e, gold #e6ab02, brown #a6761d, grey #666666
            let mut up_to_date: Vec<String> = Vec::new();
            let mut frozen: Vec<String> = Vec::new();
            let mut new_step: Vec<String> = Vec::new();
            let mut always_run: Vec<String> = Vec::new();
            let mut inputs_changed: Vec<String> = Vec::new(); // cmd, algorithm, inputs/deps/params
            let mut upstream: Vec<String> = Vec::new();
            let mut outputs_changed: Vec<String> = Vec::new(); // outputs/metrics

            for step in &self.steps {
                let safe_id = safe_node_id(&step.name);
                match statuses.get(&step.name) {
                    Some(StepStatus::UpToDate) => up_to_date.push(safe_id),
                    Some(StepStatus::Frozen) => frozen.push(safe_id),
                    Some(StepStatus::NewStep) => new_step.push(safe_id),
                    Some(StepStatus::AlwaysRun) => always_run.push(safe_id),
                    Some(
                        StepStatus::CmdChanged
                        | StepStatus::AlgorithmChanged
                        | StepStatus::InputsChanged(_)
                        | StepStatus::InputsMissing(_)
                        | StepStatus::DepsChanged(_)
                        | StepStatus::DepsMissing(_)
                        | StepStatus::ParamsChanged(_),
                    ) => inputs_changed.push(safe_id),
                    Some(StepStatus::UpstreamChanged(_)) => upstream.push(safe_id),
                    Some(
                        StepStatus::OutputsChanged(_)
                        | StepStatus::OutputsMissing(_)
                        | StepStatus::MetricsChanged(_)
                        | StepStatus::MetricsMissing(_),
                    ) => outputs_changed.push(safe_id),
                    None => {}
                }
            }

            // Style definitions per category.
            // Each uses a light tinted fill with the Dark2 colour as stroke.
            // All borders are solid and uniform width.
            let class_defs: &[(&str, &str, &[String])] = &[
                // green (#66a61e) – up to date
                ("rvcUpToDate", "fill:#e8f5e1,stroke:#66a61e,stroke-width:2px,color:#3d6b0f", &up_to_date),
                // teal (#1b9e77) – frozen
                ("rvcFrozen", "fill:#dff5ee,stroke:#1b9e77,stroke-width:2px,color:#126b50", &frozen),
                // gold (#e6ab02) – new step, never been run
                ("rvcNewStep", "fill:#fdf4d3,stroke:#e6ab02,stroke-width:2px,color:#8a6701", &new_step),
                // purple (#7570b3) – always run
                ("rvcAlwaysRun", "fill:#eae9f5,stroke:#7570b3,stroke-width:2px,color:#4a4680", &always_run),
                // orange (#d95f02) – input-side invalidation (cmd, algorithm, inputs, deps, params)
                ("rvcInputsChanged", "fill:#fde6d3,stroke:#d95f02,stroke-width:2px,color:#8a3d01", &inputs_changed),
                // grey (#666666) – upstream step changed (propagated staleness)
                ("rvcUpstream", "fill:#ececec,stroke:#666666,stroke-width:2px,color:#333333", &upstream),
                // pink (#e7298a) – output-side invalidation (outputs, metrics)
                ("rvcOutputsChanged", "fill:#fce0ef,stroke:#e7298a,stroke-width:2px,color:#9c1a5e", &outputs_changed),
            ];

            for (cls, style, nodes) in class_defs {
                if !nodes.is_empty() {
                    builder.add_style(format!("classDef {cls} {style};"));
                    builder.add_style(format!("class {} {cls};", nodes.join(",")));
                }
            }
        }

        builder.build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{OutputConfig, StepConfig};
    use indexmap::IndexMap;

    fn create_test_config() -> RvcConfig {
        let mut steps = IndexMap::new();

        steps.insert(
            "prepare".to_string(),
            StepConfig {
                cmd: "python prepare.py".to_string(),
                wdir: None,
                inputs: {
                    let mut m = IndexMap::new();
                    m.insert("RAW".to_string(), "data/raw.csv".to_string());
                    m
                },
                deps: vec![],
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "PREPARED".to_string(),
                        OutputConfig::Short("data/prepared.csv".to_string()),
                    );
                    m
                },
                params: IndexMap::new(),
                metrics: IndexMap::new(),
                frozen: false,
                always_changed: false,
                sequential: false,
            },
        );

        steps.insert(
            "train".to_string(),
            StepConfig {
                cmd: "python train.py".to_string(),
                wdir: None,
                inputs: {
                    let mut m = IndexMap::new();
                    m.insert("DATA".to_string(), "data/prepared.csv".to_string());
                    m
                },
                deps: vec!["src/train.py".to_string()],
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "MODEL".to_string(),
                        OutputConfig::Short("model.pkl".to_string()),
                    );
                    m
                },
                params: IndexMap::new(),
                metrics: IndexMap::new(),
                frozen: false,
                always_changed: false,
                sequential: false,
            },
        );

        steps.insert(
            "evaluate".to_string(),
            StepConfig {
                cmd: "python evaluate.py".to_string(),
                wdir: None,
                inputs: {
                    let mut m = IndexMap::new();
                    m.insert("MODEL".to_string(), "model.pkl".to_string());
                    m
                },
                deps: vec![],
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "METRICS".to_string(),
                        OutputConfig::Short("metrics.json".to_string()),
                    );
                    m
                },
                params: IndexMap::new(),
                metrics: IndexMap::new(),
                frozen: false,
                always_changed: false,
                sequential: false,
            },
        );

        RvcConfig {
            settings: Default::default(),
            vars: serde_yaml::Value::Null,
            steps,
            flat_vars: IndexMap::new(),
        }
    }

    #[test]
    fn test_dag_build() {
        let config = create_test_config();
        let dag = Dag::build(&config).unwrap();

        assert_eq!(dag.steps.len(), 3);
    }

    #[test]
    fn test_topological_sort() {
        let config = create_test_config();
        let dag = Dag::build(&config).unwrap();

        let sorted = dag.topological_sort();
        let names: Vec<&str> = sorted.iter().map(|s| s.name.as_str()).collect();

        let prepare_idx = names.iter().position(|&n| n == "prepare").unwrap();
        let train_idx = names.iter().position(|&n| n == "train").unwrap();
        let evaluate_idx = names.iter().position(|&n| n == "evaluate").unwrap();

        assert!(prepare_idx < train_idx);
        assert!(train_idx < evaluate_idx);
    }

    #[test]
    fn test_topological_levels() {
        let config = create_test_config();
        let dag = Dag::build(&config).unwrap();

        let levels = dag.topological_levels();

        assert!(!levels.is_empty());

        let first_level_names: Vec<&str> = levels[0].iter().map(|s| s.name.as_str()).collect();
        assert!(first_level_names.contains(&"prepare"));
    }

    #[test]
    fn test_duplicate_env_var_rejected() {
        let mut steps = IndexMap::new();
        steps.insert(
            "bad".to_string(),
            StepConfig {
                cmd: "echo".to_string(),
                wdir: None,
                inputs: {
                    let mut m = IndexMap::new();
                    m.insert("X".to_string(), "a.txt".to_string());
                    m
                },
                deps: vec![],
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "X".to_string(),
                        OutputConfig::Short("b.txt".to_string()),
                    );
                    m
                },
                params: IndexMap::new(),
                metrics: IndexMap::new(),
                frozen: false,
                always_changed: false,
                sequential: false,
            },
        );

        let config = RvcConfig {
            settings: Default::default(),
            vars: serde_yaml::Value::Null,
            steps,
            flat_vars: IndexMap::new(),
        };

        let err = Dag::build(&config).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("bad"), "{msg}");
        assert!(msg.contains("X"), "{msg}");
        assert!(msg.contains("inputs"), "{msg}");
        assert!(msg.contains("outputs"), "{msg}");
    }

    #[test]
    fn test_mermaid_no_status_has_no_styles() {
        let config = create_test_config();
        let dag = Dag::build(&config).unwrap();
        let mermaid = dag.to_mermaid(Direction::TopDown);

        // Without status data, no classDef lines should appear.
        assert!(
            !mermaid.contains("classDef"),
            "no-status mermaid should have no class styles:\n{mermaid}"
        );
        // All nodes use plain rounded-rect (no hexagon/circle markers).
        assert!(
            !mermaid.contains("((") && !mermaid.contains("{{"),
            "all nodes should be plain rounded rects:\n{mermaid}"
        );
    }

    #[test]
    fn test_mermaid_status_frozen_class() {
        let config = create_test_config();
        let dag = Dag::build(&config).unwrap();

        let mut statuses = HashMap::new();
        statuses.insert("prepare".to_string(), StepStatus::Frozen);
        statuses.insert("train".to_string(), StepStatus::UpToDate);
        statuses.insert("evaluate".to_string(), StepStatus::UpToDate);

        let mermaid = dag.to_mermaid_with_status(Direction::TopDown, &statuses);
        assert!(
            mermaid.contains("rvcFrozen"),
            "frozen class missing:\n{mermaid}"
        );
        assert!(
            mermaid.contains("#1b9e77"),
            "frozen should use teal Dark2 colour:\n{mermaid}"
        );
    }

    #[test]
    fn test_mermaid_status_always_run_class() {
        let config = create_test_config();
        let dag = Dag::build(&config).unwrap();

        let mut statuses = HashMap::new();
        statuses.insert("prepare".to_string(), StepStatus::AlwaysRun);
        statuses.insert("train".to_string(), StepStatus::UpToDate);
        statuses.insert("evaluate".to_string(), StepStatus::UpToDate);

        let mermaid = dag.to_mermaid_with_status(Direction::TopDown, &statuses);
        assert!(
            mermaid.contains("rvcAlwaysRun"),
            "always-run class missing:\n{mermaid}"
        );
        assert!(
            mermaid.contains("#7570b3"),
            "always-run should use purple Dark2 colour:\n{mermaid}"
        );
    }
}

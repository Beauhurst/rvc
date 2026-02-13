use crate::config::RvcConfig;
use crate::error::{Result, RvcError};
use crate::mermaid::{Direction, Edge, FlowchartBuilder, Node, NodeShape};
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
                    let marker = match statuses.and_then(|m| m.get(&s.name)) {
                        Some(status) if status.needs_run() => "○",
                        Some(_) => "⏺",
                        None => "·",
                    };
                    format!("{} {}", marker, s.name)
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

        // Add nodes for each step with appropriate shapes
        for step in &self.steps {
            let shape = if step.config.frozen {
                NodeShape::Hexagon
            } else if step.config.always_changed {
                NodeShape::Circle
            } else {
                NodeShape::RoundedRect
            };

            let label = if step.config.frozen {
                format!("{} ❄", step.name)
            } else if step.config.always_changed {
                format!("{} ↻", step.name)
            } else {
                step.name.clone()
            };

            let safe_id = safe_node_id(&step.name);
            builder.add_node(Node::new(&safe_id, &label).with_shape(shape));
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
            let mut up_to_date_nodes: Vec<String> = Vec::new();
            let mut needs_run_nodes: Vec<String> = Vec::new();

            for step in &self.steps {
                let safe_id = safe_node_id(&step.name);
                match statuses.get(&step.name) {
                    Some(status) if status.needs_run() => needs_run_nodes.push(safe_id),
                    Some(_) => up_to_date_nodes.push(safe_id),
                    None => {}
                }
            }

            if !up_to_date_nodes.is_empty() {
                builder.add_style(
                    "classDef rvcUpToDate fill:#e8f5e9,stroke:#2e7d32,stroke-width:2px,color:#1b5e20;",
                );
                builder.add_style(format!("class {} rvcUpToDate;", up_to_date_nodes.join(",")));
            }
            if !needs_run_nodes.is_empty() {
                builder.add_style(
                    "classDef rvcNeedsRun fill:#ffebee,stroke:#c62828,stroke-width:2px,color:#b71c1c;",
                );
                builder.add_style(format!("class {} rvcNeedsRun;", needs_run_nodes.join(",")));
            }
        } else {
            // Fallback styling when status data is not available.
            let mut frozen_nodes: Vec<String> = Vec::new();
            let mut always_changed_nodes: Vec<String> = Vec::new();

            for step in &self.steps {
                let safe_id = safe_node_id(&step.name);
                if step.config.frozen {
                    frozen_nodes.push(safe_id);
                } else if step.config.always_changed {
                    always_changed_nodes.push(safe_id);
                }
            }

            if !frozen_nodes.is_empty() {
                builder.add_style(
                    "classDef rvcFrozen fill:#e0f7fa,stroke:#00acc1,stroke-width:2px,color:#004d40;",
                );
                builder.add_style(format!("class {} rvcFrozen;", frozen_nodes.join(",")));
            }
            if !always_changed_nodes.is_empty() {
                builder.add_style(
                    "classDef rvcAlwaysChanged fill:#fff3e0,stroke:#ff9800,stroke-width:2px,color:#e65100,stroke-dasharray:5 3;",
                );
                builder.add_style(format!(
                    "class {} rvcAlwaysChanged;",
                    always_changed_nodes.join(",")
                ));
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
    fn test_mermaid_frozen_fallback_style() {
        let mut steps = IndexMap::new();
        steps.insert(
            "frozen_step".to_string(),
            StepConfig {
                cmd: "echo frozen".to_string(),
                wdir: None,
                inputs: IndexMap::new(),
                deps: vec![],
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "F".to_string(),
                        OutputConfig::Short("out/f.txt".to_string()),
                    );
                    m
                },
                params: IndexMap::new(),
                metrics: IndexMap::new(),
                frozen: true,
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

        let dag = Dag::build(&config).unwrap();
        let mermaid = dag.to_mermaid(Direction::TopDown);

        assert!(mermaid.contains("❄"), "frozen label missing snowflake:\n{mermaid}");
        assert!(
            mermaid.contains("rvcFrozen"),
            "frozen class style missing:\n{mermaid}"
        );
        assert!(
            mermaid.contains("{{") && mermaid.contains("}}"),
            "frozen node should be hexagon:\n{mermaid}"
        );
    }

    #[test]
    fn test_mermaid_always_changed_fallback_style() {
        let mut steps = IndexMap::new();
        steps.insert(
            "always_step".to_string(),
            StepConfig {
                cmd: "echo always".to_string(),
                wdir: None,
                inputs: IndexMap::new(),
                deps: vec![],
                outputs: {
                    let mut m = IndexMap::new();
                    m.insert(
                        "A".to_string(),
                        OutputConfig::Short("out/a.txt".to_string()),
                    );
                    m
                },
                params: IndexMap::new(),
                metrics: IndexMap::new(),
                frozen: false,
                always_changed: true,
                sequential: false,
            },
        );

        let config = RvcConfig {
            settings: Default::default(),
            vars: serde_yaml::Value::Null,
            steps,
            flat_vars: IndexMap::new(),
        };

        let dag = Dag::build(&config).unwrap();
        let mermaid = dag.to_mermaid(Direction::TopDown);

        assert!(mermaid.contains("↻"), "always_changed label missing loop marker:\n{mermaid}");
        assert!(
            mermaid.contains("rvcAlwaysChanged"),
            "always_changed class style missing:\n{mermaid}"
        );
        assert!(
            mermaid.contains("((") && mermaid.contains("))"),
            "always_changed node should be circle:\n{mermaid}"
        );
    }
}

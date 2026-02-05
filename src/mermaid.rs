/// A simple Mermaid flowchart builder for generating DAG visualizations.
///
/// Generates Mermaid flowchart syntax that can be rendered by:
/// - GitHub/GitLab markdown
/// - Mermaid Live Editor (https://mermaid.live)
/// - VS Code with Mermaid extension
/// - Any Mermaid.js compatible renderer

use std::fmt::Write;

/// Direction of the flowchart
#[derive(Debug, Clone, Copy, Default)]
pub enum Direction {
    /// Top to bottom (default)
    #[default]
    TopDown,
    /// Bottom to top
    BottomUp,
    /// Left to right
    LeftRight,
    /// Right to left
    RightLeft,
}

impl Direction {
    fn as_str(&self) -> &'static str {
        match self {
            Direction::TopDown => "TD",
            Direction::BottomUp => "BT",
            Direction::LeftRight => "LR",
            Direction::RightLeft => "RL",
        }
    }
}

/// Shape of a node in the flowchart
#[derive(Debug, Clone, Copy, Default)]
pub enum NodeShape {
    /// Rectangle with rounded corners [text]
    #[default]
    RoundedRect,
    /// Rectangle with sharp corners
    Rectangle,
    /// Stadium shape ([text])
    Stadium,
    /// Diamond shape {text}
    Diamond,
    /// Circle ((text))
    Circle,
    /// Hexagon {{text}}
    Hexagon,
}

/// A node in the flowchart
#[derive(Debug, Clone)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub shape: NodeShape,
}

impl Node {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shape: NodeShape::default(),
        }
    }

    pub fn with_shape(mut self, shape: NodeShape) -> Self {
        self.shape = shape;
        self
    }

    fn render(&self) -> String {
        let escaped_label = self.label.replace('"', "'");
        match self.shape {
            NodeShape::RoundedRect => format!("{}[{}]", self.id, escaped_label),
            NodeShape::Rectangle => format!("{}[/{}\\]", self.id, escaped_label),
            NodeShape::Stadium => format!("{}([{}])", self.id, escaped_label),
            NodeShape::Diamond => format!("{}{{\"{}\"}}",self.id, escaped_label),
            NodeShape::Circle => format!("{}(({}))", self.id, escaped_label),
            NodeShape::Hexagon => format!("{}{{{{{}}}}}",self.id, escaped_label),
        }
    }
}

/// Type of edge/link between nodes
#[derive(Debug, Clone, Copy, Default)]
pub enum EdgeStyle {
    /// Solid arrow -->
    #[default]
    Arrow,
    /// Dotted arrow -.->
    DottedArrow,
    /// Thick arrow ==>
    ThickArrow,
    /// No arrow ---
    Line,
}

impl EdgeStyle {
    fn as_str(&self) -> &'static str {
        match self {
            EdgeStyle::Arrow => "-->",
            EdgeStyle::DottedArrow => "-.->",
            EdgeStyle::ThickArrow => "==>",
            EdgeStyle::Line => "---",
        }
    }
}

/// An edge connecting two nodes
#[derive(Debug, Clone)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub style: EdgeStyle,
}

impl Edge {
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            label: None,
            style: EdgeStyle::default(),
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_style(mut self, style: EdgeStyle) -> Self {
        self.style = style;
        self
    }

    fn render(&self) -> String {
        match &self.label {
            Some(label) => format!(
                "{} {}|{}| {}",
                self.from,
                self.style.as_str(),
                label,
                self.to
            ),
            None => format!("{} {} {}", self.from, self.style.as_str(), self.to),
        }
    }
}

/// A subgraph/group of nodes
#[derive(Debug, Clone)]
pub struct Subgraph {
    pub id: String,
    pub title: String,
    pub nodes: Vec<String>,
}

impl Subgraph {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            nodes: Vec::new(),
        }
    }

    pub fn add_node(&mut self, node_id: impl Into<String>) {
        self.nodes.push(node_id.into());
    }
}

/// Builder for creating Mermaid flowchart diagrams
#[derive(Debug, Default)]
pub struct FlowchartBuilder {
    direction: Direction,
    title: Option<String>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    subgraphs: Vec<Subgraph>,
    styles: Vec<String>,
}

impl FlowchartBuilder {
    /// Create a new flowchart builder
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the flowchart direction
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// Set the diagram title (rendered as accTitle)
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Add a node to the flowchart
    pub fn add_node(&mut self, node: Node) -> &mut Self {
        self.nodes.push(node);
        self
    }

    /// Add an edge between nodes
    pub fn add_edge(&mut self, edge: Edge) -> &mut Self {
        self.edges.push(edge);
        self
    }

    /// Add a subgraph
    pub fn add_subgraph(&mut self, subgraph: Subgraph) -> &mut Self {
        self.subgraphs.push(subgraph);
        self
    }

    /// Add a custom style definition
    pub fn add_style(&mut self, style: impl Into<String>) -> &mut Self {
        self.styles.push(style.into());
        self
    }

    /// Build the Mermaid diagram string wrapped in markdown code fences
    pub fn build(&self) -> String {
        let mut output = String::new();

        // Opening code fence
        writeln!(output, "```mermaid").unwrap();

        // Header
        writeln!(output, "flowchart {}", self.direction.as_str()).unwrap();

        // Title if present
        if let Some(title) = &self.title {
            writeln!(output, "    accTitle: {}", title).unwrap();
        }

        // Nodes
        for node in &self.nodes {
            writeln!(output, "    {}", node.render()).unwrap();
        }

        // Subgraphs
        for subgraph in &self.subgraphs {
            writeln!(output, "    subgraph {}[{}]", subgraph.id, subgraph.title).unwrap();
            for node_id in &subgraph.nodes {
                writeln!(output, "        {}", node_id).unwrap();
            }
            writeln!(output, "    end").unwrap();
        }

        // Edges
        for edge in &self.edges {
            writeln!(output, "    {}", edge.render()).unwrap();
        }

        // Styles
        for style in &self.styles {
            writeln!(output, "    {}", style).unwrap();
        }

        // Closing code fence
        writeln!(output, "```").unwrap();

        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_flowchart() {
        let mut builder = FlowchartBuilder::new().direction(Direction::TopDown);

        builder.add_node(Node::new("A", "Start"));
        builder.add_node(Node::new("B", "Process"));
        builder.add_node(Node::new("C", "End"));
        builder.add_edge(Edge::new("A", "B"));
        builder.add_edge(Edge::new("B", "C"));

        let output = builder.build();
        assert!(output.starts_with("```mermaid\n"));
        assert!(output.ends_with("```\n"));
        assert!(output.contains("flowchart TD"));
        assert!(output.contains("A[Start]"));
        assert!(output.contains("A --> B"));
    }

    #[test]
    fn test_labeled_edges() {
        let mut builder = FlowchartBuilder::new();
        builder.add_edge(Edge::new("A", "B").with_label("yes"));

        let output = builder.build();
        assert!(output.contains("A -->|yes| B"));
    }

    #[test]
    fn test_diamond_shape() {
        let mut builder = FlowchartBuilder::new();
        builder.add_node(Node::new("decision", "Is it ready?").with_shape(NodeShape::Diamond));

        let output = builder.build();
        assert!(output.contains("decision{\"Is it ready?\"}"));
    }
}

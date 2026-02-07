/// A simple Mermaid flowchart builder for generating DAG visualizations.
use std::fmt::Write;

/// Direction of the flowchart
#[derive(Debug, Clone, Copy, Default)]
pub enum Direction {
    #[default]
    TopDown,
    BottomUp,
    LeftRight,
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
    #[default]
    RoundedRect,
    Circle,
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
            NodeShape::Circle => format!("{}(({}))", self.id, escaped_label),
            NodeShape::Hexagon => format!("{}{{{{{}}}}}", self.id, escaped_label),
        }
    }
}

/// An edge connecting two nodes
#[derive(Debug, Clone)]
pub struct Edge {
    pub from: String,
    pub to: String,
}

impl Edge {
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
        }
    }

    fn render(&self) -> String {
        format!("{} --> {}", self.from, self.to)
    }
}

/// Builder for creating Mermaid flowchart diagrams
#[derive(Debug, Default)]
pub struct FlowchartBuilder {
    direction: Direction,
    title: Option<String>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    styles: Vec<String>,
}

impl FlowchartBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn add_node(&mut self, node: Node) -> &mut Self {
        self.nodes.push(node);
        self
    }

    pub fn add_edge(&mut self, edge: Edge) -> &mut Self {
        self.edges.push(edge);
        self
    }

    pub fn add_style(&mut self, style: impl Into<String>) -> &mut Self {
        self.styles.push(style.into());
        self
    }

    /// Build the Mermaid diagram string wrapped in markdown code fences
    pub fn build(&self) -> String {
        let mut output = String::new();

        writeln!(output, "```mermaid").unwrap();
        writeln!(output, "flowchart {}", self.direction.as_str()).unwrap();

        if let Some(title) = &self.title {
            writeln!(output, "    accTitle: {}", title).unwrap();
        }

        for node in &self.nodes {
            writeln!(output, "    {}", node.render()).unwrap();
        }

        for edge in &self.edges {
            writeln!(output, "    {}", edge.render()).unwrap();
        }

        for style in &self.styles {
            writeln!(output, "    {}", style).unwrap();
        }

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
}

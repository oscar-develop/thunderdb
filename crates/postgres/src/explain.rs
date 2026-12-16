//! Plan from `EXPLAIN (FORMAT JSON)` turned into a tree that's easy to draw.

use serde_json::{Map, Value};

/// Prefix put in front of the user's statement.
pub fn prefix(analyze: bool) -> &'static str {
    if analyze {
        "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) "
    } else {
        "EXPLAIN (FORMAT JSON) "
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanNode {
    /// `Seq Scan on customers c`, `Index Scan using pk on t`…
    pub title: String,
    pub total_cost: f64,
    /// Estimated rows per loop.
    pub plan_rows: f64,
    /// With `ANALYZE`: actual rows per loop, loops and milliseconds per loop.
    pub actual_rows: Option<f64>,
    pub loops: f64,
    pub actual_ms: Option<f64>,
    /// The node's own time, without its children's, in total (all loops).
    pub self_ms: Option<f64>,
    /// The rest of the node's data (filters, conditions, buffers…), in order.
    pub details: Vec<(String, String)>,
    pub children: Vec<PlanNode>,
}

impl PlanNode {
    /// How many times off the row estimate is (≥ 1), if it was run.
    pub fn misestimate(&self) -> Option<f64> {
        let actual = self.actual_rows?.max(1.0);
        let planned = self.plan_rows.max(1.0);
        Some((actual / planned).max(planned / actual))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub root: PlanNode,
    pub planning_ms: Option<f64>,
    pub execution_ms: Option<f64>,
    /// The slowest thing in the whole plan, to draw the bars in proportion.
    pub slowest_self_ms: f64,
}

/// Reads the output of `EXPLAIN (FORMAT JSON)`: an array with an object that holds `Plan`.
pub fn parse(json: &str) -> Option<Plan> {
    let value: Value = serde_json::from_str(json).ok()?;
    let top = match &value {
        Value::Array(items) => items.first()?.as_object()?,
        Value::Object(map) => map,
        _ => return None,
    };
    let root = node(top.get("Plan")?.as_object()?);
    let mut plan = Plan {
        planning_ms: top.get("Planning Time").and_then(Value::as_f64),
        execution_ms: top.get("Execution Time").and_then(Value::as_f64),
        slowest_self_ms: 0.0,
        root,
    };
    plan.slowest_self_ms = slowest(&plan.root);
    Some(plan)
}

fn slowest(node: &PlanNode) -> f64 {
    node.children
        .iter()
        .map(slowest)
        .fold(node.self_ms.unwrap_or(0.0), f64::max)
}

const MAIN: &[&str] = &[
    "Node Type",
    "Plans",
    "Total Cost",
    "Plan Rows",
    "Actual Rows",
    "Actual Loops",
    "Actual Total Time",
    "Relation Name",
    "Alias",
    "Index Name",
    "Schema",
    "Parent Relationship",
    "Parallel Aware",
    "Async Capable",
    "Startup Cost",
    "Plan Width",
    "Actual Startup Time",
];

fn node(map: &Map<String, Value>) -> PlanNode {
    let text = |key: &str| map.get(key).and_then(Value::as_str);
    let number = |key: &str| map.get(key).and_then(Value::as_f64);
    // Like in EXPLAIN's text: `Delete on t` instead of `ModifyTable`.
    let node_type = match (text("Node Type"), text("Operation")) {
        (Some("ModifyTable"), Some(operation)) => operation,
        (node_type, _) => node_type.unwrap_or("?"),
    };
    let mut title = node_type.to_owned();
    if map.get("Parallel Aware").and_then(Value::as_bool) == Some(true) {
        title = format!("Parallel {title}");
    }
    if let Some(index) = text("Index Name") {
        title.push_str(&format!(" using {index}"));
    }
    if let Some(relation) = text("Relation Name") {
        title.push_str(&format!(" on {relation}"));
        if let Some(alias) = text("Alias").filter(|a| *a != relation) {
            title.push_str(&format!(" {alias}"));
        }
    }
    let children: Vec<PlanNode> = map
        .get("Plans")
        .and_then(Value::as_array)
        .map(|plans| {
            plans
                .iter()
                .filter_map(Value::as_object)
                .map(node)
                .collect()
        })
        .unwrap_or_default();
    let loops = number("Actual Loops").unwrap_or(1.0);
    let actual_ms = number("Actual Total Time");
    let self_ms = actual_ms.map(|ms| {
        let inner: f64 = children
            .iter()
            .filter_map(|c| Some(c.actual_ms? * c.loops))
            .sum();
        (ms * loops - inner).max(0.0)
    });
    let details = map
        .iter()
        .filter(|(key, value)| {
            // Block counters at zero are just noise.
            !MAIN.contains(&key.as_str())
                && !(*key == "Operation"
                    || (key.ends_with(" Blocks") && value.as_f64() == Some(0.0)))
        })
        .map(|(key, value)| (key.clone(), show(value)))
        .collect();
    PlanNode {
        title,
        total_cost: number("Total Cost").unwrap_or(0.0),
        plan_rows: number("Plan Rows").unwrap_or(0.0),
        actual_rows: number("Actual Rows"),
        loops,
        actual_ms,
        self_ms,
        details,
        children,
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(show).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANALYZED: &str = r#"[{"Plan": {"Node Type": "Hash Join", "Parallel Aware": false,
        "Join Type": "Inner", "Startup Cost": 1.0, "Total Cost": 40.5, "Plan Rows": 100,
        "Plan Width": 8, "Actual Startup Time": 0.1, "Actual Total Time": 2.0,
        "Actual Rows": 1000, "Actual Loops": 1, "Hash Cond": "(a.id = b.a_id)",
        "Plans": [
          {"Node Type": "Seq Scan", "Parent Relationship": "Outer", "Relation Name": "a",
           "Alias": "a", "Total Cost": 10, "Plan Rows": 500, "Actual Total Time": 0.5,
           "Actual Rows": 500, "Actual Loops": 1},
          {"Node Type": "Index Scan", "Index Name": "b_pk", "Relation Name": "b", "Alias": "x",
           "Total Cost": 20, "Plan Rows": 1, "Actual Total Time": 0.01, "Actual Rows": 2,
           "Actual Loops": 100, "Filter": "(b.flag)"}
        ]},
      "Planning Time": 0.2, "Triggers": [], "Execution Time": 2.3}]"#;

    #[test]
    fn reads_an_analyzed_plan() {
        let plan = parse(ANALYZED).unwrap();
        assert_eq!(plan.root.title, "Hash Join");
        assert_eq!(plan.planning_ms, Some(0.2));
        assert_eq!(plan.execution_ms, Some(2.3));
        assert_eq!(plan.root.children.len(), 2);
        assert_eq!(plan.root.children[0].title, "Seq Scan on a");
        assert_eq!(plan.root.children[1].title, "Index Scan using b_pk on b x");
        // 2.0 - 0.5 - 0.01 × 100 loops.
        let own = plan.root.self_ms.unwrap();
        assert!((own - 0.5).abs() < 1e-9, "{own}");
        assert_eq!(plan.root.misestimate(), Some(10.0));
        assert!(
            plan.root
                .details
                .contains(&("Hash Cond".into(), "(a.id = b.a_id)".into()))
        );
        assert!(plan.root.details.iter().all(|(k, _)| k != "Plans"));
        // The index: 0.01 ms × 100 loops.
        assert!((plan.slowest_self_ms - 1.0).abs() < 1e-9);
    }

    #[test]
    fn reads_a_plain_plan_and_rejects_garbage() {
        let plan =
            parse(r#"[{"Plan": {"Node Type": "Result", "Total Cost": 0.01, "Plan Rows": 1}}]"#)
                .unwrap();
        assert_eq!(plan.root.actual_rows, None);
        assert_eq!(plan.root.misestimate(), None);
        assert!(parse("no").is_none());
        assert!(parse("[]").is_none());
    }
}

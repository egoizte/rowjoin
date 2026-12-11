//! Query plan (EXPLAIN): the DBMS reply is parsed into a common node tree, each node's self time and
//! row-count estimate error are computed, tips are built from the tree and table info,
//! and two plans of one query can be compared.
//!
//! Only pure functions without database access live here: tests check them on sample replies. Running EXPLAIN,
//! the rollback transaction for ANALYZE and reading table info are in `db::explain`.

use crate::db::IndexInfo;
use crate::sql::{self, Dialect, Tok};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

/// The form in which the DBMS returned the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// PostgreSQL: `EXPLAIN (FORMAT JSON)`
    PgJson,
    /// MySQL 8: `EXPLAIN ANALYZE` and `EXPLAIN FORMAT=TREE`
    MyTree,
    /// MariaDB (`ANALYZE FORMAT=JSON`, `EXPLAIN FORMAT=JSON`) and old MySQL (`EXPLAIN FORMAT=JSON`)
    MyJson,
    /// SQLite: `EXPLAIN QUERY PLAN`
    SqliteEqp,
}

/// What a node does — for tips and labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpKind {
    /// Reading the whole table
    FullScan,
    /// Reading via an index
    IndexScan,
    Join,
    Sort,
    #[default]
    Other,
}

/// A node's table. The DBMS often names it by the query alias — the real name is found by [`resolve_rels`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rel {
    pub schema: Option<String>,
    pub name: String,
    pub alias: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Node {
    /// Operation as named by the DBMS: "Seq Scan", "Hash Join", "Table scan on o", "SEARCH t USING INDEX i (a=?)"
    pub op: String,
    pub kind: OpKind,
    pub rel: Option<Rel>,
    pub index: Option<String>,
    /// Row filter condition (Filter, attached_condition)
    pub filter: Option<String>,
    /// The node's other properties: DBMS label and value
    pub props: Vec<(String, String)>,
    pub depth: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Planner estimate: cost (including children) and rows per loop
    pub cost: Option<f64>,
    pub est_rows: Option<f64>,
    /// Actual (ANALYZE): rows per loop and how many loops there were
    pub rows: Option<f64>,
    pub loops: Option<f64>,
    /// Node time including children and self time, ms
    pub time: Option<f64>,
    pub self_time: Option<f64>,
    /// Pages from cache and disk: including children and self (PostgreSQL, BUFFERS)
    pub hit: Option<f64>,
    pub read: Option<f64>,
    pub self_hit: Option<f64>,
    pub self_read: Option<f64>,
    /// Temporary file pages written
    pub temp_written: Option<f64>,
    /// Rows discarded by the filter, over all loops
    pub removed: Option<f64>,
    /// The node never ran (ANALYZE)
    pub never_executed: bool,
}

impl Node {
    /// Property by DBMS label.
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn prop_num(&self, key: &str) -> Option<f64> {
        self.prop(key).and_then(|v| v.trim().parse().ok())
    }

    /// Total rows over all loops.
    pub fn total_rows(&self) -> Option<f64> {
        self.rows.map(|r| r * self.loops.unwrap_or(1.0))
    }

    /// How many times the planner was off (≥ 1) and in which direction: `true` — more rows arrived than expected.
    pub fn misestimate(&self) -> Option<(f64, bool)> {
        if self.never_executed {
            return None;
        }
        let (e, a) = (self.est_rows?.max(1.0), self.rows?.max(1.0));
        Some(if a >= e { (a / e, true) } else { (e / a, false) })
    }

    /// Table name for the label: the real name and the alias, if different.
    pub fn rel_label(&self) -> Option<String> {
        let r = self.rel.as_ref()?;
        let name = match &r.schema {
            Some(s) if !s.is_empty() => format!("{s}.{}", r.name),
            _ => r.name.clone(),
        };
        Some(match &r.alias {
            Some(a) if *a != r.name => format!("{name} {a}"),
            _ => name,
        })
    }
}

/// Trigger time (PostgreSQL, ANALYZE).
#[derive(Clone, Debug, Default)]
pub struct TriggerTime {
    pub name: String,
    /// Foreign key constraint, if this is its check
    pub constraint: Option<String>,
    pub ms: f64,
}

/// A plan table: size, statistics and indexes (from the server catalog).
#[derive(Clone, Debug, Default)]
pub struct TableStats {
    pub schema: String,
    pub name: String,
    /// Rows by server statistics (approximate)
    pub rows: Option<f64>,
    pub bytes: Option<f64>,
    /// When statistics were last collected
    pub last_analyze: Option<String>,
    /// Statistics were never collected (PostgreSQL)
    pub never_analyzed: bool,
    /// Rows changed since the last ANALYZE, live and dead (PostgreSQL)
    pub modified: Option<f64>,
    pub live: Option<f64>,
    pub dead: Option<f64>,
    pub columns: Vec<String>,
    pub indexes: Vec<IndexInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Info,
    Warning,
}

/// A plan tip: what is wrong and what to try.
#[derive(Clone, Debug)]
pub struct Tip {
    pub level: Level,
    /// Node the tip refers to
    pub node: Option<usize>,
    pub text: String,
    /// Query worth trying (inserted into the console, not run itself)
    pub fix: Option<String>,
    /// For ordering: how many milliseconds (or other units) stand behind the tip
    pub weight: f64,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub format: Format,
    pub dialect: Dialect,
    /// The query ran (ANALYZE): actual time and rows are present
    pub analyzed: bool,
    /// Query the plan was built for
    pub sql: String,
    /// DBMS reply as-is (for copying)
    pub raw: String,
    /// Nodes in tree-walk order: a parent before its children, the root first
    pub nodes: Vec<Node>,
    pub planning_ms: Option<f64>,
    pub execution_ms: Option<f64>,
    pub jit_ms: Option<f64>,
    pub triggers: Vec<TriggerTime>,
    pub tables: Vec<TableStats>,
    pub tips: Vec<Tip>,
    /// Notes on the plan: "changes rolled back", "without execution, because…"
    pub notes: Vec<String>,
}

impl Plan {
    fn new(format: Format, dialect: Dialect, analyzed: bool, raw: &str) -> Self {
        Self {
            format,
            dialect,
            analyzed,
            sql: String::new(),
            raw: raw.to_string(),
            nodes: Vec::new(),
            planning_ms: None,
            execution_ms: None,
            jit_ms: None,
            triggers: Vec::new(),
            tables: Vec::new(),
            tips: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// Total query time: "Execution Time" or the root's time.
    pub fn total_time(&self) -> Option<f64> {
        self.execution_ms.or_else(|| self.nodes.first()?.time)
    }

    pub fn root_cost(&self) -> Option<f64> {
        self.nodes.first()?.cost
    }

    pub fn has_time(&self) -> bool {
        self.nodes.iter().any(|n| n.time.is_some())
    }

    pub fn has_cost(&self) -> bool {
        self.nodes.iter().any(|n| n.cost.is_some())
    }

    pub fn has_rows(&self) -> bool {
        self.nodes.iter().any(|n| n.rows.is_some() || n.est_rows.is_some())
    }

    pub fn has_buffers(&self) -> bool {
        self.nodes.iter().any(|n| n.hit.is_some() || n.read.is_some())
    }

    /// Info about the node's table.
    pub fn stats_of(&self, n: &Node) -> Option<&TableStats> {
        let r = n.rel.as_ref()?;
        let same = |a: &str, b: &str| if self.dialect == Dialect::Postgres { a == b } else { a.eq_ignore_ascii_case(b) };
        self.tables.iter().find(|t| same(&t.name, &r.name) && r.schema.as_deref().is_none_or(|s| same(s, &t.schema)))
    }

    /// Share of the node's self time in the query time (0…1).
    pub fn share(&self, n: &Node) -> f64 {
        match (n.self_time, self.total_time()) {
            (Some(s), Some(t)) if t > 0.0 => (s / t).min(1.0),
            _ => 0.0,
        }
    }
}

// ---------------------------------------------------------------- numbers for humans

/// A number: "1 234 567", "12.5", "0.25". Thousands and decimal separators follow the language.
pub fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    let abs = v.abs();
    let digits = if abs >= 100.0 || abs == abs.trunc() {
        0
    } else if abs >= 10.0 {
        1
    } else {
        2
    };
    let s = format!("{abs:.digits$}");
    let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push_str(t_static!("thousands-separator"));
        }
        out.push(c);
    }
    if let Some(f) = frac.map(|f| f.trim_end_matches('0')).filter(|f| !f.is_empty()) {
        out.push_str(t_static!("decimal-separator"));
        out.push_str(f);
    }
    if v < 0.0 { format!("−{out}") } else { out }
}

/// Milliseconds: "0.12 ms", "12.3 ms", "1.25 s".
pub fn fmt_ms(ms: f64) -> String {
    if ms >= 1000.0 { t!("plan-unit-s", v = fmt_num(ms / 1000.0)) } else { t!("plan-unit-ms", v = fmt_num(ms)) }
}

/// Size in bytes: "512 B", "12 KB", "3.4 MB", "1.2 GB".
pub fn fmt_bytes(b: f64) -> String {
    const K: f64 = 1024.0;
    if b < K {
        t!("plan-unit-b", v = fmt_num(b))
    } else if b < K * K {
        t!("plan-unit-kb", v = fmt_num(b / K))
    } else if b < K * K * K {
        t!("plan-unit-mb", v = fmt_num(b / K / K))
    } else {
        t!("plan-unit-gb", v = fmt_num(b / K / K / K))
    }
}

/// PostgreSQL pages (8 KB each) as a size.
pub fn fmt_pages(pages: f64) -> String {
    fmt_bytes(pages * 8192.0)
}

/// Percentages without a fraction (but not "0 %", if there is a share).
fn pct(part: f64, whole: f64) -> String {
    if whole <= 0.0 {
        return "0".into();
    }
    let p = part / whole * 100.0;
    if p > 0.0 && p < 1.0 { fmt_num((p * 10.0).round() / 10.0) } else { fmt_num(p.round()) }
}

// ---------------------------------------------------------------- values from JSON

/// A number from JSON: MySQL writes some numbers as strings ("filtered": "33.33").
fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Simple object values as node properties; string lists joined by commas. `skip` — keys already parsed.
fn scalar_props(v: &Value, skip: &[&str]) -> Vec<(String, String)> {
    let Some(m) = v.as_object() else { return Vec::new() };
    let mut out = Vec::new();
    for (k, val) in m {
        if skip.contains(&k.as_str()) {
            continue;
        }
        let s = match val {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Array(items) if !items.is_empty() && items.iter().all(|i| i.is_string() || i.is_number()) => {
                items.iter().map(|i| i.as_str().map(str::to_string).unwrap_or_else(|| i.to_string())).collect::<Vec<_>>().join(", ")
            }
            _ => continue,
        };
        out.push((k.clone(), s));
    }
    out
}

fn parse_error(e: impl std::fmt::Display) -> String {
    t!("plan-parse-failed", error = e.to_string())
}

fn push(nodes: &mut Vec<Node>, mut n: Node, parent: Option<usize>) -> usize {
    let i = nodes.len();
    n.parent = parent;
    n.depth = parent.map_or(0, |p| nodes[p].depth + 1);
    if let Some(p) = parent {
        nodes[p].children.push(i);
    }
    nodes.push(n);
    i
}

/// Self time and pages: the node minus its children (not below zero — for CTEs and subplans time may be double-counted).
fn finish(nodes: &mut [Node]) {
    for i in (0..nodes.len()).rev() {
        let (mut t, mut h, mut r) = (0.0, 0.0, 0.0);
        for &c in &nodes[i].children {
            t += nodes[c].time.unwrap_or(0.0);
            h += nodes[c].hit.unwrap_or(0.0);
            r += nodes[c].read.unwrap_or(0.0);
        }
        let n = &mut nodes[i];
        n.self_time = n.time.map(|x| (x - t).max(0.0));
        n.self_hit = n.hit.map(|x| (x - h).max(0.0));
        n.self_read = n.read.map(|x| (x - r).max(0.0));
    }
}

// ---------------------------------------------------------------- PostgreSQL

/// Parses the PostgreSQL `EXPLAIN (FORMAT JSON)` reply.
pub fn parse_pg(raw: &str, analyzed: bool) -> Result<Plan, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(parse_error)?;
    let top = v.as_array().and_then(|a| a.first()).unwrap_or(&v);
    let root = top.get("Plan").ok_or_else(|| parse_error("Plan"))?;
    let mut plan = Plan::new(Format::PgJson, Dialect::Postgres, analyzed, raw);
    pg_node(root, &mut plan.nodes, None, 1.0, analyzed);
    plan.planning_ms = num(top, "Planning Time");
    plan.execution_ms = num(top, "Execution Time");
    plan.jit_ms = top.get("JIT").and_then(|j| j.get("Timing")).and_then(|t| num(t, "Total"));
    if let Some(list) = top.get("Triggers").and_then(Value::as_array) {
        for t in list {
            plan.triggers.push(TriggerTime {
                name: text(t, "Trigger Name").unwrap_or_default(),
                constraint: text(t, "Constraint Name"),
                ms: num(t, "Time").unwrap_or(0.0),
            });
        }
    }
    finish(&mut plan.nodes);
    Ok(plan)
}

/// A PostgreSQL node. `procs` — how many processes run the subtree (under Gather — workers plus the leader):
/// time there is averaged over processes, and `time × loops` must be divided by their number.
fn pg_node(v: &Value, nodes: &mut Vec<Node>, parent: Option<usize>, procs: f64, analyzed: bool) {
    const USED: &[&str] = &[
        "Node Type",
        "Plans",
        "Relation Name",
        "Schema",
        "Alias",
        "Index Name",
        "Total Cost",
        "Plan Rows",
        "Actual Total Time",
        "Actual Rows",
        "Actual Loops",
        "Filter",
        "Parallel Aware",
        "Join Type",
        "Strategy",
        "Operation",
        "Scan Direction",
    ];
    let node_type = text(v, "Node Type").unwrap_or_default();
    let join = text(v, "Join Type").filter(|j| j != "Inner");
    let mut op = match node_type.as_str() {
        "Aggregate" => match text(v, "Strategy").as_deref() {
            Some("Hashed") => "HashAggregate".to_string(),
            Some("Sorted") => "GroupAggregate".to_string(),
            Some("Mixed") => "MixedAggregate".to_string(),
            _ => node_type.clone(),
        },
        "ModifyTable" => text(v, "Operation").unwrap_or_else(|| node_type.clone()),
        "Nested Loop" => match &join {
            Some(j) => format!("Nested Loop {j} Join"),
            None => node_type.clone(),
        },
        t if t.ends_with(" Join") => match &join {
            Some(j) => t.replacen(" Join", &format!(" {j} Join"), 1),
            None => node_type.clone(),
        },
        _ => node_type.clone(),
    };
    if v.get("Parallel Aware").and_then(Value::as_bool) == Some(true) {
        op = format!("Parallel {op}");
    }
    if text(v, "Scan Direction").as_deref() == Some("Backward") {
        op.push_str(" Backward");
    }
    let kind = match node_type.as_str() {
        "Seq Scan" => OpKind::FullScan,
        "Index Scan" | "Index Only Scan" | "Bitmap Heap Scan" | "Bitmap Index Scan" => OpKind::IndexScan,
        "Nested Loop" | "Hash Join" | "Merge Join" => OpKind::Join,
        "Sort" | "Incremental Sort" => OpKind::Sort,
        _ => OpKind::Other,
    };
    let loops = num(v, "Actual Loops").filter(|_| analyzed);
    let never = loops == Some(0.0);
    let sum = |keys: &[&str]| -> Option<f64> {
        let vals: Vec<f64> = keys.iter().filter_map(|k| num(v, k)).collect();
        (!vals.is_empty()).then(|| vals.iter().sum())
    };
    let n = Node {
        op,
        kind,
        rel: text(v, "Relation Name").map(|name| Rel { schema: text(v, "Schema"), name, alias: text(v, "Alias") }),
        index: text(v, "Index Name"),
        filter: text(v, "Filter"),
        props: scalar_props(v, USED),
        cost: num(v, "Total Cost"),
        est_rows: num(v, "Plan Rows"),
        rows: num(v, "Actual Rows").filter(|_| analyzed),
        loops,
        time: num(v, "Actual Total Time").filter(|_| analyzed).map(|t| t * loops.unwrap_or(1.0) / procs),
        hit: sum(&["Shared Hit Blocks", "Local Hit Blocks"]),
        read: sum(&["Shared Read Blocks", "Local Read Blocks"]),
        temp_written: num(v, "Temp Written Blocks"),
        removed: num(v, "Rows Removed by Filter").map(|r| r * loops.unwrap_or(1.0)),
        never_executed: never,
        ..Default::default()
    };
    let i = push(nodes, n, parent);
    let child_procs = if node_type.starts_with("Gather") {
        num(v, "Workers Launched").or_else(|| num(v, "Workers Planned")).map_or(procs, |w| w + 1.0)
    } else {
        procs
    };
    for c in v.get("Plans").and_then(Value::as_array).into_iter().flatten() {
        pg_node(c, nodes, Some(i), child_procs, analyzed);
    }
}

// ---------------------------------------------------------------- MySQL 8: tree

const NUM: &str = r"\d+(?:\.\d+)?(?:e[+-]?\d+)?";

static TREE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^(.*?)(?:\s+\(cost=({NUM})(?:\.\.({NUM}))? rows=({NUM})\))?(?:\s*\(actual time=({NUM})\.\.({NUM}) rows=({NUM}) loops=({NUM})\))?(\s*\(never executed\))?\s*$"
    ))
    .expect("MySQL plan line expression")
});

/// "Table scan on o", "Index lookup on o using idx (a=b)", "Single-row index lookup on c using PRIMARY (id=o.c)".
static TREE_TABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:scan|lookup|search) on (`[^`]+`|\S+)(?:\s+using\s+(`[^`]+`|\S+))?").expect("MySQL plan table expression"));

fn unquote_backticks(s: &str) -> String {
    s.strip_prefix('`').and_then(|s| s.strip_suffix('`')).map_or_else(|| s.to_string(), |s| s.replace("``", "`"))
}

/// Parses the MySQL 8 `EXPLAIN ANALYZE` / `EXPLAIN FORMAT=TREE` reply: lines "-> operation  (cost=… rows=…) (actual time=…)".
/// Nesting is by indentation.
pub fn parse_my_tree(raw: &str, analyzed: bool) -> Result<Plan, String> {
    let mut plan = Plan::new(Format::MyTree, Dialect::MySql, analyzed, raw);
    let nodes = &mut plan.nodes;
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for line in raw.lines() {
        let body = line.trim_start();
        let indent = line.len() - body.len();
        let Some(body) = body.strip_prefix("->") else {
            // continuation of a long operation on the next line
            if let Some(last) = nodes.last_mut()
                && !body.trim().is_empty()
            {
                last.op.push(' ');
                last.op.push_str(body.trim());
            }
            continue;
        };
        let Some(c) = TREE_LINE.captures(body.trim()) else { continue };
        let g = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<f64>().ok());
        while stack.last().is_some_and(|(ind, _)| *ind >= indent) {
            stack.pop();
        }
        let op = c.get(1).map_or("", |m| m.as_str()).trim().to_string();
        let never = c.get(9).is_some();
        let loops = if never { Some(0.0) } else { g(8) };
        let (mut rel, mut index) = (None, None);
        if let Some(t) = TREE_TABLE.captures(&op) {
            let name = unquote_backticks(&t[1]);
            if !name.starts_with('<') {
                rel = Some(Rel { schema: None, name, alias: None });
            }
            index = t.get(2).map(|m| unquote_backticks(m.as_str()));
        }
        let low = op.to_lowercase();
        let kind = if low.starts_with("table scan on") && rel.is_some() {
            OpKind::FullScan
        } else if low.contains("index") && (low.contains(" scan on") || low.contains(" lookup on") || low.contains(" search on")) {
            OpKind::IndexScan
        } else if low.contains("join") || low.starts_with("nested loop") {
            OpKind::Join
        } else if low.starts_with("sort") {
            OpKind::Sort
        } else {
            OpKind::Other
        };
        let n = Node {
            filter: op.strip_prefix("Filter: ").map(str::to_string),
            op,
            kind,
            rel,
            index,
            cost: g(3).or(g(2)),
            est_rows: g(4),
            rows: if never { Some(0.0) } else { g(7) },
            loops,
            time: if never { Some(0.0) } else { g(6).map(|t| t * loops.unwrap_or(1.0)) },
            never_executed: never,
            ..Default::default()
        };
        let i = push(nodes, n, stack.last().map(|(_, i)| *i));
        stack.push((indent, i));
    }
    if nodes.is_empty() {
        return Err(parse_error(raw.lines().next().unwrap_or_default()));
    }
    // the MySQL filter is a separate node above the table read: the condition and discarded rows belong to the read itself
    for i in 0..nodes.len() {
        let Some(p) = nodes[i].parent else { continue };
        if nodes[i].kind == OpKind::FullScan && nodes[p].filter.is_some() && nodes[p].children.len() == 1 {
            nodes[i].filter = nodes[p].filter.clone();
            if let (Some(read), Some(kept)) = (nodes[i].total_rows(), nodes[p].total_rows()) {
                nodes[i].removed = Some((read - kept).max(0.0));
            }
        }
    }
    finish(nodes);
    Ok(plan)
}

// ---------------------------------------------------------------- MariaDB and old MySQL: JSON

/// Parses the MySQL `EXPLAIN FORMAT=JSON` reply or MariaDB `ANALYZE FORMAT=JSON` / `EXPLAIN FORMAT=JSON` reply.
pub fn parse_my_json(raw: &str, analyzed: bool) -> Result<Plan, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(parse_error)?;
    let mut plan = Plan::new(Format::MyJson, Dialect::MySql, analyzed, raw);
    my_walk(&v, &mut plan.nodes, None, analyzed);
    if plan.nodes.is_empty() {
        return Err(parse_error("query_block"));
    }
    plan.execution_ms = v.get("query_block").and_then(|q| num(q, "r_total_time_ms")).filter(|_| analyzed);
    // MariaDB writes times inconsistently: a table node has its own, a sort sometimes includes reading its input and sometimes not,
    // a query block has everything. Time including children is the larger of its own and the children's sum (for link nodes — the sum)
    for i in (0..plan.nodes.len()).rev() {
        let kids: Vec<f64> = plan.nodes[i].children.iter().filter_map(|&c| plan.nodes[c].time).collect();
        if !kids.is_empty() {
            let sum: f64 = kids.iter().sum();
            let n = &mut plan.nodes[i];
            n.time = Some(n.time.map_or(sum, |t| t.max(sum)));
        }
    }
    finish(&mut plan.nodes);
    Ok(plan)
}

/// MySQL-JSON operation label by key; `None` — a key without its own node (walked through).
fn my_op(key: &str, v: &Value) -> Option<String> {
    Some(match key {
        "query_block" => match num(v, "select_id") {
            Some(id) => format!("SELECT #{id}"),
            None => "Query".into(),
        },
        "ordering_operation" => {
            if v.get("using_filesort").and_then(Value::as_bool) == Some(true) {
                "Sort (filesort)".into()
            } else {
                "Ordering".into()
            }
        }
        "filesort" => "Sort (filesort)".into(),
        "grouping_operation" => "Group".into(),
        "duplicates_removal" => "Distinct".into(),
        "temporary_table" => "Temporary table".into(),
        "union_result" => "Union".into(),
        "read_sorted_file" => "Read sorted file".into(),
        "materialized_from_subquery" => "Materialize".into(),
        "windowing" => "Window".into(),
        "block-nl-join" => "Block nested loop join".into(),
        _ => return None,
    })
}

fn my_access_op(access: &str) -> (&'static str, OpKind) {
    match access {
        "ALL" => ("Table scan", OpKind::FullScan),
        "hash_ALL" => ("Hash join scan", OpKind::FullScan),
        "index" => ("Index scan", OpKind::IndexScan),
        "range" | "hash_range" => ("Index range scan", OpKind::IndexScan),
        "ref" | "hash_ref" => ("Index lookup", OpKind::IndexScan),
        "eq_ref" | "hash_eq_ref" => ("Single-row index lookup", OpKind::IndexScan),
        "ref_or_null" => ("Index lookup (or NULL)", OpKind::IndexScan),
        "index_merge" | "hash_index_merge" => ("Index merge", OpKind::IndexScan),
        "fulltext" => ("Full-text index search", OpKind::IndexScan),
        "unique_subquery" | "index_subquery" => ("Index subquery", OpKind::IndexScan),
        "const" | "system" => ("Constant row", OpKind::Other),
        _ => ("Table", OpKind::Other),
    }
}

fn my_walk(v: &Value, nodes: &mut Vec<Node>, parent: Option<usize>, analyzed: bool) {
    match v {
        Value::Array(items) => {
            for it in items {
                my_walk(it, nodes, parent, analyzed);
            }
        }
        Value::Object(m) => {
            for (k, child) in m {
                if k == "table" && child.is_object() {
                    let i = my_table(child, nodes, parent, analyzed);
                    my_walk(child, nodes, Some(i), analyzed);
                } else if k == "nested_loop" && child.as_array().is_some_and(|a| a.len() > 1) {
                    let n = Node { op: "Nested loop".into(), kind: OpKind::Join, ..Default::default() };
                    let i = push(nodes, n, parent);
                    my_walk(child, nodes, Some(i), analyzed);
                } else if let Some(op) = child.is_object().then(|| my_op(k, child)).flatten() {
                    let n = Node {
                        op,
                        kind: if k.contains("sort") || k == "ordering_operation" { OpKind::Sort } else { OpKind::Other },
                        props: scalar_props(child, &[]),
                        cost: child.get("cost_info").and_then(|c| num(c, "query_cost")).or_else(|| num(child, "cost")),
                        time: num(child, "r_total_time_ms").filter(|_| analyzed),
                        rows: num(child, "r_output_rows").filter(|_| analyzed),
                        loops: num(child, "r_loops").filter(|_| analyzed),
                        filter: text(child, "attached_condition"),
                        ..Default::default()
                    };
                    let i = push(nodes, n, parent);
                    my_walk(child, nodes, Some(i), analyzed);
                } else if child.is_object() || child.is_array() {
                    my_walk(child, nodes, parent, analyzed);
                }
            }
        }
        _ => {}
    }
}

/// A MySQL-JSON table node.
fn my_table(t: &Value, nodes: &mut Vec<Node>, parent: Option<usize>, analyzed: bool) -> usize {
    let name = text(t, "table_name").unwrap_or_default();
    let access = text(t, "access_type").unwrap_or_default();
    let (label, kind) = my_access_op(&access);
    let rel = (!name.is_empty() && !name.starts_with('<')).then(|| Rel { schema: None, name: name.clone(), alias: None });
    let loops = num(t, "r_loops").filter(|_| analyzed);
    let rows = num(t, "r_rows").filter(|_| analyzed);
    let time = match (num(t, "r_table_time_ms"), num(t, "r_other_time_ms")) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
    }
    .filter(|_| analyzed);
    let removed = match (rows, num(t, "r_filtered")) {
        (Some(r), Some(f)) if analyzed => Some(r * loops.unwrap_or(1.0) * (1.0 - f / 100.0).max(0.0)),
        _ => None,
    };
    let n = Node {
        op: format!("{label} on {name}"),
        kind: if rel.is_none() && kind == OpKind::FullScan { OpKind::Other } else { kind },
        rel,
        index: text(t, "key"),
        filter: text(t, "attached_condition"),
        props: scalar_props(t, &["table_name"]),
        cost: t.get("cost_info").and_then(|c| num(c, "prefix_cost")).or_else(|| num(t, "cost")),
        est_rows: num(t, "rows_examined_per_scan").or_else(|| num(t, "rows")),
        rows,
        loops,
        time,
        removed,
        never_executed: analyzed && loops == Some(0.0),
        ..Default::default()
    };
    push(nodes, n, parent)
}

// ---------------------------------------------------------------- SQLite

/// Parses the SQLite `EXPLAIN QUERY PLAN` reply: rows (id, parent, detail).
pub fn parse_sqlite(rows: &[(i64, i64, String)]) -> Result<Plan, String> {
    let mut raw = String::new();
    let mut plan = Plan::new(Format::SqliteEqp, Dialect::Sqlite, false, "");
    let mut by_id: HashMap<i64, usize> = HashMap::new();
    for (id, parent, detail) in rows {
        let parent = by_id.get(parent).copied();
        let mut n = Node { op: detail.clone(), ..Default::default() };
        sqlite_detail(detail, &mut n);
        let i = push(&mut plan.nodes, n, parent);
        raw.push_str(&format!("{}{detail}\n", "  ".repeat(plan.nodes[i].depth)));
        by_id.insert(*id, i);
    }
    if plan.nodes.is_empty() {
        return Err(t!("plan-sqlite-empty"));
    }
    plan.raw = raw;
    Ok(plan)
}

/// Table, index and operation kind from a SQLite plan line:
/// "SCAN t", "SCAN orders AS o", "SEARCH t USING INDEX i (a=?)", "SEARCH t USING AUTOMATIC COVERING INDEX (b=?)".
fn sqlite_detail(detail: &str, n: &mut Node) {
    let words: Vec<&str> = detail.split_whitespace().collect();
    let first = words.first().copied().unwrap_or("");
    if first.starts_with("USE") && detail.contains("TEMP B-TREE") {
        n.kind = OpKind::Sort;
        return;
    }
    if first != "SCAN" && first != "SEARCH" {
        return;
    }
    let mut i = 1;
    if words.get(i) == Some(&"TABLE") {
        i += 1;
    }
    let Some(name) = words.get(i) else { return };
    let using = detail.find(" USING ").map(|p| &detail[p + 7..]);
    let real = !name.starts_with('(') && !matches!(*name, "CONSTANT" | "SUBQUERY" | "COMPOUND");
    if real {
        let alias = (words.get(i + 1) == Some(&"AS")).then(|| words.get(i + 2).map(|a| a.to_string())).flatten();
        n.rel = Some(Rel { schema: None, name: name.trim_matches('"').to_string(), alias });
    }
    if let Some(u) = using {
        let uw: Vec<&str> = u.split_whitespace().collect();
        if let Some(p) = uw.iter().position(|w| *w == "INDEX")
            && let Some(ix) = uw.get(p + 1).filter(|w| !w.starts_with('('))
        {
            n.index = Some(ix.to_string());
        } else if u.contains("PRIMARY KEY") {
            n.index = Some("PRIMARY KEY".into());
        }
    }
    n.kind = if first == "SEARCH" || using.is_some() {
        OpKind::IndexScan
    } else if real {
        OpKind::FullScan
    } else {
        OpKind::Other
    };
}

// ---------------------------------------------------------------- query tables

/// Resolves real table names: MySQL, MariaDB and SQLite name a table by its query alias.
pub fn resolve_rels(plan: &mut Plan, sql: &str) {
    let d = plan.dialect;
    let mentions = crate::complete::table_mentions(sql, d);
    let same = |a: &str, b: &str| if d == Dialect::Postgres { a == b } else { a.eq_ignore_ascii_case(b) };
    for n in &mut plan.nodes {
        let Some(rel) = &mut n.rel else { continue };
        if plan.format == Format::PgJson {
            // PostgreSQL names the real table; the schema is present in VERBOSE
            if rel.schema.is_none()
                && let Some(m) = mentions.iter().find(|m| same(&m.name, &rel.name) && m.schema.is_some())
            {
                rel.schema = m.schema.clone();
            }
            continue;
        }
        if let Some(m) = mentions.iter().find(|m| m.alias.as_deref().is_some_and(|a| same(a, &rel.name))) {
            rel.alias = Some(std::mem::replace(&mut rel.name, m.name.clone()));
            rel.schema = m.schema.clone();
        } else if let Some(m) = mentions.iter().find(|m| same(&m.name, &rel.name)) {
            rel.schema = m.schema.clone();
        }
    }
}

/// Strips EXPLAIN at the start of a query — the plan is built for the query itself:
/// `EXPLAIN ANALYZE …`, `EXPLAIN (ANALYZE, BUFFERS) …`, `EXPLAIN FORMAT=JSON …`, `EXPLAIN QUERY PLAN …`.
pub fn strip_explain(q: &str, d: Dialect) -> &str {
    let toks: Vec<sql::Token> =
        sql::tokenize(q, d).into_iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment)).collect();
    let word = |i: usize| toks.get(i).filter(|t| t.kind == Tok::Word).map(|t| q[t.start..t.end].to_ascii_uppercase());
    if word(0).as_deref() != Some("EXPLAIN") && word(0).as_deref() != Some("ANALYZE") {
        return q;
    }
    // MariaDB: ANALYZE SELECT … is also an executed plan; ANALYZE without a following query is statistics collection, leave it alone
    let mut i = 1;
    if word(0).as_deref() == Some("ANALYZE") && !matches!(word(1).as_deref(), Some("SELECT" | "FORMAT" | "UPDATE" | "DELETE" | "INSERT")) {
        return q;
    }
    loop {
        match toks.get(i) {
            Some(t) if &q[t.start..t.end] == "(" => {
                let mut depth = 0;
                while let Some(t) = toks.get(i) {
                    match &q[t.start..t.end] {
                        "(" => depth += 1,
                        ")" => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            Some(_) => match word(i).as_deref() {
                Some("ANALYZE" | "ANALYSE" | "VERBOSE" | "EXTENDED" | "PARTITIONS" | "QUERY" | "PLAN") => i += 1,
                Some("FORMAT") => i += if toks.get(i + 1).is_some_and(|t| &q[t.start..t.end] == "=") { 3 } else { 2 },
                _ => break,
            },
            None => break,
        }
    }
    toks.get(i).map_or("", |t| &q[t.start..])
}

/// The query only reads: it can be run for a plan (ANALYZE) without risk to data.
/// Write keywords anywhere (except strings and comments), INTO, and anything that is not SELECT / WITH / VALUES / TABLE mean a write.
pub fn is_read_query(q: &str, d: Dialect) -> bool {
    if !sql::is_row_query(q) {
        return false;
    }
    let toks: Vec<sql::Token> =
        sql::tokenize(q, d).into_iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment)).collect();
    !toks.iter().enumerate().any(|(i, t)| {
        // REPLACE(…), INSERT(…) in MySQL are string functions, not writes
        let call = toks.get(i + 1).is_some_and(|n| &q[n.start..n.end] == "(");
        t.kind == Tok::Word
            && !call
            && matches!(
                q[t.start..t.end].to_ascii_uppercase().as_str(),
                "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE" | "INTO" | "CREATE" | "DROP" | "ALTER" | "TRUNCATE" | "CALL" | "LOCK" | "SHARE"
            )
    })
}

// ---------------------------------------------------------------- tips

/// How much memory to give a sort or a hash if `kb` spilled to disk: the same data needs more
/// room in memory than on disk — with a threefold margin, up to the next power of two, at least 16 MB.
fn work_mem_mb(kb: f64) -> u64 {
    let need = (kb * 3.0 / 1024.0).ceil().max(16.0) as u64;
    need.next_power_of_two()
}

fn qualified(d: Dialect, schema: Option<&str>, table: &str) -> String {
    let q = |s: &str| if needs_quotes(d, s) { sql::quote_ident(d, s) } else { s.to_string() };
    match schema.filter(|s| !s.is_empty() && !(d == Dialect::Sqlite && *s == "main")) {
        Some(s) => format!("{}.{}", q(s), q(table)),
        None => q(table),
    }
}

fn needs_quotes(d: Dialect, name: &str) -> bool {
    let plain = name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_' || (d != Dialect::Postgres && c.is_ascii_alphabetic()))
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && (d != Dialect::Postgres || !name.chars().any(|c| c.is_ascii_uppercase()));
    !plain || sql::is_keyword(&name.to_ascii_uppercase())
}

fn analyze_sql(d: Dialect, schema: Option<&str>, table: &str) -> String {
    match d {
        Dialect::MySql => format!("ANALYZE TABLE {};", qualified(d, schema, table)),
        _ => format!("ANALYZE {};", qualified(d, schema, table)),
    }
}

/// CREATE INDEX with a readable name; in PostgreSQL — CONCURRENTLY, so writes to the table are not stopped.
fn create_index_sql(d: Dialect, schema: Option<&str>, table: &str, cols: &[String]) -> String {
    let mut name = format!("{table}_{}_idx", cols.join("_")).to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_");
    name.truncate(60);
    let list = cols.iter().map(|c| if needs_quotes(d, c) { sql::quote_ident(d, c) } else { c.clone() }).collect::<Vec<_>>().join(", ");
    let target = qualified(d, schema, table);
    match d {
        Dialect::Postgres => format!("CREATE INDEX CONCURRENTLY {name} ON {target} ({list});"),
        Dialect::Sqlite => {
            // in SQLite the schema goes on the index name, not on the table
            let (prefix, table) = target.rsplit_once('.').map_or((String::new(), target.as_str()), |(s, t)| (format!("{s}."), t));
            format!("CREATE INDEX {prefix}{name} ON {table} ({list});")
        }
        _ => format!("CREATE INDEX {name} ON {target} ({list});"),
    }
}

/// Table columns from a condition worth indexing: first equality comparisons, then one
/// range comparison. Only plain columns (not inside functions) and only known table columns.
/// A condition with OR is not analyzed: a single-column index will not help it.
/// `quals` — how the table is named in the condition (name and alias); a name with another prefix is another table's column.
pub fn filter_columns(expr: &str, d: Dialect, cols: &[String], quals: &[String]) -> Vec<String> {
    let toks: Vec<sql::Token> =
        sql::tokenize(expr, d).into_iter().filter(|t| !matches!(t.kind, Tok::Space | Tok::LineComment | Tok::BlockComment)).collect();
    let s = |i: usize| toks.get(i).map_or("", |t| &expr[t.start..t.end]);
    let up = |i: usize| toks.get(i).filter(|t| t.kind == Tok::Word).map(|t| expr[t.start..t.end].to_ascii_uppercase()).unwrap_or_default();
    if (0..toks.len()).any(|i| up(i) == "OR") {
        return Vec::new();
    }
    let canon = |name: &str, quoted: bool| -> Option<String> {
        cols.iter()
            .find(|c| match d {
                Dialect::Postgres if quoted => c.as_str() == name,
                Dialect::Postgres => c.as_str() == name.to_lowercase(),
                _ => c.eq_ignore_ascii_case(name),
            })
            .cloned()
    };
    let unq = |i: usize| {
        let t = &toks[i];
        if t.kind == Tok::QuotedIdent && t.end >= t.start + 2 {
            let q = &expr[t.start..t.start + 1];
            (expr[t.start + 1..t.end - 1].replace(&q.repeat(2), q), true)
        } else {
            (expr[t.start..t.end].to_string(), false)
        }
    };
    // function parentheses: a name inside is an expression, not a column
    let mut func_depth: Vec<bool> = Vec::new();
    let (mut eq, mut range): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        if s(i) == "(" {
            let prev_word =
                i > 0 && toks[i - 1].kind == Tok::Word && !matches!(up(i - 1).as_str(), "AND" | "NOT" | "IN" | "ANY" | "ALL" | "SOME" | "EXISTS");
            func_depth.push(prev_word);
            i += 1;
            continue;
        }
        if s(i) == ")" {
            func_depth.pop();
            i += 1;
            continue;
        }
        let name_tok =
            matches!(t.kind, Tok::Word | Tok::QuotedIdent) && !(t.kind == Tok::Word && sql::is_keyword(&up(i)) && canon(s(i), false).is_none());
        if !name_tok || func_depth.iter().any(|f| *f) || (i > 0 && s(i - 1) == ":") || (i > 0 && s(i - 1) == ".") {
            i += 1;
            continue;
        }
        // a.b.c: the last name is the column, the second-to-last is the table
        let start = i;
        let mut col_i = i;
        while s(col_i + 1) == "." && toks.get(col_i + 2).is_some_and(|t| matches!(t.kind, Tok::Word | Tok::QuotedIdent)) {
            col_i += 2;
        }
        let qual = (col_i > start).then(|| unq(col_i - 2).0);
        let next = col_i + 1;
        i = next;
        if s(next) == "(" {
            continue; // function call
        }
        if let Some(q) = &qual
            && !quals.iter().any(|x| x.eq_ignore_ascii_case(q))
        {
            continue;
        }
        let (name, quoted) = unq(col_i);
        let Some(col) = canon(&name, quoted) else { continue };
        // the operator on the right (after closing parentheses and `::type` casts) or on the left
        let mut j = next;
        loop {
            if s(j) == ")" {
                j += 1;
            } else if s(j) == ":" && s(j + 1) == ":" {
                j += 3;
            } else {
                break;
            }
        }
        let mut k = start;
        while k > 0 && s(k - 1) == "(" {
            k -= 1;
        }
        let left = k.checked_sub(1).map(s).unwrap_or("");
        let left2 = k.checked_sub(2).map(s).unwrap_or("");
        let right = s(j);
        let op_word = up(j);
        // IS NOT NULL filters almost nothing (MySQL adds it to join conditions itself) — no reason for an index
        let is_eq = (right == "=" && s(j + 1) != "=")
            || (op_word == "IS" && up(j + 1) != "NOT")
            || op_word == "IN"
            || (left == "=" && !matches!(left2, "<" | ">" | "!"));
        let is_range = (matches!(right, "<" | ">" | "~") && !(right == "<" && s(j + 1) == ">"))
            || matches!(op_word.as_str(), "BETWEEN" | "LIKE")
            || matches!(left, "<" | ">")
            || (left == "=" && matches!(left2, "<" | ">"));
        if is_eq {
            if !eq.contains(&col) {
                eq.push(col);
            }
        } else if is_range && !range.contains(&col) {
            range.push(col);
        }
    }
    range.retain(|c| !eq.contains(c));
    eq.extend(range.into_iter().take(1));
    eq.truncate(3);
    eq
}

/// There is a join above the node: only there does a row-count error change the plan choice (join method and order).
/// At the root or under a single grouping it no longer matters.
fn join_above(plan: &Plan, i: usize) -> bool {
    let mut p = plan.nodes[i].parent;
    while let Some(j) = p {
        if plan.nodes[j].kind == OpKind::Join {
            return true;
        }
        p = plan.nodes[j].parent;
    }
    false
}

/// A node under LIMIT, a semi-join or EXISTS: fewer rows than estimated by design — reading stopped early.
fn stopped_early(plan: &Plan, i: usize) -> bool {
    let mut p = plan.nodes[i].parent;
    while let Some(j) = p {
        let op = plan.nodes[j].op.to_lowercase();
        if op.starts_with("limit") || op.contains("semi join") || op.contains("anti join") || op.contains("exists") {
            return true;
        }
        p = plan.nodes[j].parent;
    }
    false
}

/// Builds plan tips: from most to least important.
pub fn tips(plan: &Plan) -> Vec<Tip> {
    let d = plan.dialect;
    let mut out: Vec<Tip> = Vec::new();
    let total = plan.total_time();
    let weight = |n: &Node| n.time.or(n.cost).unwrap_or(0.0);
    // rows left after the filter: in PostgreSQL a node's rows are already filtered, in MySQL and MariaDB they are read
    let kept = |n: &Node| n.total_rows().map(|t| if plan.format == Format::PgJson { t } else { (t - n.removed.unwrap_or(0.0)).max(0.0) });
    let mut tip = |level, node: Option<usize>, text: String, fix: Option<String>, weight: f64| out.push(Tip { level, node, text, fix, weight });

    for (i, n) in plan.nodes.iter().enumerate() {
        let share = plan.share(n);
        let stats = plan.stats_of(n);
        let table = n.rel.as_ref().map(|r| r.name.clone()).unwrap_or_default();
        let schema = n.rel.as_ref().and_then(|r| r.schema.clone()).or_else(|| stats.map(|s| s.schema.clone()));

        // memory: a sort or hash spilled to disk
        let mut spilled = false;
        if n.prop("Sort Space Type") == Some("Disk") {
            let kb = n.prop_num("Sort Space Used").unwrap_or(0.0);
            tip(
                Level::Warning,
                Some(i),
                t!("plan-tip-sort-disk", size = fmt_bytes(kb * 1024.0)),
                Some(format!("SET work_mem = '{}MB';", work_mem_mb(kb))),
                weight(n),
            );
            spilled = true;
        }
        if let Some(b) = n.prop_num("Hash Batches").filter(|b| *b > 1.0) {
            let kb = n.prop_num("Peak Memory Usage").unwrap_or(0.0) * b;
            tip(
                Level::Warning,
                Some(i),
                t!("plan-tip-hash-batches", batches = fmt_num(b)),
                Some(format!("SET work_mem = '{}MB';", work_mem_mb(kb))),
                weight(n),
            );
            spilled = true;
        }
        if n.prop_num("HashAgg Batches").is_some_and(|b| b > 1.0) || n.prop_num("Disk Usage").is_some_and(|k| k > 0.0) {
            let kb = n.prop_num("Disk Usage").unwrap_or(0.0);
            tip(
                Level::Warning,
                Some(i),
                t!("plan-tip-hashagg-disk", size = fmt_bytes(kb * 1024.0)),
                Some(format!("SET work_mem = '{}MB';", work_mem_mb(kb))),
                weight(n),
            );
            spilled = true;
        }
        if !spilled
            && n.self_time.is_some()
            && n.temp_written.is_some_and(|w| w > 0.0)
            && n.children.iter().all(|&c| plan.nodes[c].temp_written != n.temp_written)
        {
            let pages = n.temp_written.unwrap_or(0.0);
            tip(Level::Info, Some(i), t!("plan-tip-temp-files", size = fmt_pages(pages)), None, weight(n));
        }

        // the planner got the row count wrong — the cause, not the effect: the children have no such error
        if plan.analyzed
            && let Some((factor, under)) = n.misestimate()
            && factor >= 10.0
            && n.est_rows.unwrap_or(0.0).max(n.rows.unwrap_or(0.0)) * n.loops.unwrap_or(1.0).max(1.0) >= 100.0
            && (under || !stopped_early(plan, i))
            && join_above(plan, i)
            && !n.children.iter().any(|&c| plan.nodes[c].misestimate().is_some_and(|(f, u)| f >= 10.0 && u == under))
        {
            let (est, act, f) = (fmt_num(n.est_rows.unwrap_or(0.0)), fmt_num(n.rows.unwrap_or(0.0)), fmt_num(factor.round()));
            let mut text = if under {
                t!("plan-tip-misestimate-under", est = est, act = act, factor = f)
            } else {
                t!("plan-tip-misestimate-over", est = est, act = act, factor = f)
            };
            // which table the planner got wrong: the node itself or the read under the filter (in MySQL the filter is a separate node)
            let src = if n.rel.is_some() {
                Some(n)
            } else {
                n.children.first().map(|&c| &plan.nodes[c]).filter(|c| n.filter.is_some() && n.children.len() == 1 && c.rel.is_some())
            };
            let src_rel = src.and_then(|c| c.rel.as_ref());
            let src_stats = src.and_then(|c| plan.stats_of(c));
            let src_schema = src_rel.and_then(|r| r.schema.clone()).or_else(|| src_stats.map(|s| s.schema.clone()));
            let hist_cols = match (n.filter.as_deref(), src_stats, src_rel) {
                (Some(f), Some(st), Some(r)) => {
                    filter_columns(f, d, &st.columns, &[Some(r.name.clone()), r.alias.clone()].into_iter().flatten().collect::<Vec<_>>())
                }
                _ => Vec::new(),
            };
            let fix = match src_rel {
                // MySQL 8 and MariaDB: a histogram over the condition's columns is more accurate than general table statistics
                Some(r) if !hist_cols.is_empty() && matches!(plan.format, Format::MyTree | Format::MyJson) => {
                    text.push(' ');
                    text.push_str(&t!("plan-tip-misestimate-histogram"));
                    let target = qualified(d, src_schema.as_deref(), &r.name);
                    let cols =
                        hist_cols.iter().map(|c| if needs_quotes(d, c) { sql::quote_ident(d, c) } else { c.clone() }).collect::<Vec<_>>().join(", ");
                    Some(if plan.format == Format::MyTree {
                        format!("ANALYZE TABLE {target} UPDATE HISTOGRAM ON {cols};")
                    } else {
                        format!("ANALYZE TABLE {target} PERSISTENT FOR COLUMNS ({cols}) INDEXES ();")
                    })
                }
                Some(r) => {
                    text.push(' ');
                    text.push_str(&t!("plan-tip-misestimate-table"));
                    Some(analyze_sql(d, src_schema.as_deref(), &r.name))
                }
                None if n.kind == OpKind::Join => {
                    text.push(' ');
                    text.push_str(&t!("plan-tip-misestimate-join"));
                    None
                }
                None => None,
            };
            let level = if factor >= 100.0 || share >= 0.1 { Level::Warning } else { Level::Info };
            tip(level, Some(i), text, fix, weight(n) * factor.log10());
        }

        // reading the whole table for a small part of its rows
        let quals: Vec<String> = n.rel.iter().flat_map(|r| [Some(r.name.clone()), r.alias.clone()]).flatten().collect();
        let candidate = |extra: Option<&str>| -> (Vec<String>, Option<String>) {
            let Some(st) = stats else { return (Vec::new(), None) };
            let mut cols = n.filter.as_deref().map(|f| filter_columns(f, d, &st.columns, &quals)).unwrap_or_default();
            if let Some(e) = extra {
                for c in filter_columns(e, d, &st.columns, &quals) {
                    if !cols.contains(&c) {
                        cols.push(c);
                    }
                }
            }
            let existing = cols
                .first()
                .and_then(|c| st.indexes.iter().find(|ix| ix.columns.first().is_some_and(|x| x.eq_ignore_ascii_case(c))))
                .map(|ix| ix.name.clone());
            (cols, existing)
        };
        let index_advice = |text: &mut String, cols: &[String], existing: Option<String>| -> Option<String> {
            if cols.is_empty() {
                return None;
            }
            text.push(' ');
            match existing {
                Some(ix) => {
                    text.push_str(&t!("plan-tip-index-unused", index = ix, column = cols[0].clone()));
                    None
                }
                None => {
                    text.push_str(&t!("plan-tip-index-candidate", columns = cols.join(", ")));
                    Some(create_index_sql(d, schema.as_deref(), &table, cols))
                }
            }
        };
        if n.kind == OpKind::FullScan
            && let (Some(removed), Some(kept)) = (n.removed, kept(n))
            && removed >= 1000.0
            && removed / (removed + kept) >= 0.9
        {
            let mut text = t!(
                "plan-tip-filter-scan",
                table = table.clone(),
                pct = pct(removed, removed + kept),
                removed = fmt_num(removed),
                read = fmt_num(removed + kept)
            );
            let (cols, existing) = candidate(None);
            let fix = index_advice(&mut text, &cols, existing);
            tip(Level::Warning, Some(i), text, fix, weight(n));
        } else if n.kind == OpKind::FullScan
            && !plan.analyzed
            && n.filter.is_some()
            && let Some(rows) = stats.and_then(|s| s.rows).or(n.est_rows).filter(|r| *r >= 10_000.0)
        {
            // a condition without suitable columns (MySQL adds `IS NOT NULL` to joins itself) — an index will not help
            let (cols, existing) = candidate(None);
            if !cols.is_empty() {
                let mut text = t!("plan-tip-scan-estimate", table = table.clone(), rows = fmt_num(rows));
                let fix = index_advice(&mut text, &cols, existing);
                tip(if fix.is_some() { Level::Warning } else { Level::Info }, Some(i), text, fix, weight(n));
            }
        }

        // the index finds too much: the filter after it discards most rows
        if n.kind == OpKind::IndexScan
            && let (Some(removed), Some(kept)) = (n.removed, kept(n))
            && removed >= 1000.0
            && removed / (removed + kept) >= 0.5
        {
            let text = t!(
                "plan-tip-filter-index",
                index = n.index.clone().unwrap_or_default(),
                pct = pct(removed, removed + kept),
                removed = fmt_num(removed)
            );
            tip(if share >= 0.1 { Level::Warning } else { Level::Info }, Some(i), text, None, weight(n));
        }

        // the whole table — many times in a nested loop
        if n.kind == OpKind::FullScan
            && let Some(loops) = n.loops.filter(|l| *l >= 100.0)
            && n.parent.is_some_and(|p| plan.nodes[p].kind == OpKind::Join || plan.nodes[p].op.to_lowercase().contains("nested loop"))
        {
            let mut text = t!("plan-tip-loop-scan", table = table.clone(), loops = fmt_num(loops));
            let join = n.parent.and_then(|p| plan.nodes[p].prop("Join Filter").map(str::to_string));
            let (cols, existing) = candidate(join.as_deref());
            let fix = index_advice(&mut text, &cols, existing);
            tip(Level::Warning, Some(i), text, fix, weight(n));
        }

        // an inexact bitmap
        if let Some(lossy) = n.prop_num("Lossy Heap Blocks").filter(|b| *b > 0.0) {
            tip(Level::Warning, Some(i), t!("plan-tip-lossy", blocks = fmt_num(lossy)), None, weight(n));
        }

        // Index Only Scan goes to the table
        if n.op.contains("Index Only Scan")
            && let Some(hf) = n.prop_num("Heap Fetches").filter(|h| *h >= 100.0)
            && hf / n.total_rows().unwrap_or(0.0).max(1.0) >= 0.1
        {
            let fix = (!table.is_empty()).then(|| format!("VACUUM {};", qualified(d, schema.as_deref(), &table)));
            tip(if share >= 0.1 { Level::Warning } else { Level::Info }, Some(i), t!("plan-tip-heap-fetches", fetches = fmt_num(hf)), fix, weight(n));
        }

        // fewer parallel workers launched than planned
        if let (Some(planned), Some(launched)) = (n.prop_num("Workers Planned"), n.prop_num("Workers Launched"))
            && launched < planned
        {
            tip(Level::Info, Some(i), t!("plan-tip-workers", planned = fmt_num(planned), launched = fmt_num(launched)), None, weight(n));
        }

        // SQLite
        if plan.format == Format::SqliteEqp {
            if n.op.contains("AUTOMATIC") && n.op.contains("INDEX") {
                let cols = sqlite_auto_index_cols(&n.op);
                let fix = (!cols.is_empty() && !table.is_empty()).then(|| create_index_sql(d, schema.as_deref(), &table, &cols));
                tip(Level::Warning, Some(i), t!("plan-tip-sqlite-auto-index"), fix, 1.0);
            } else if n.kind == OpKind::Sort {
                let what = n.op.split(" FOR ").nth(1).unwrap_or("").to_string();
                tip(Level::Info, Some(i), t!("plan-tip-sqlite-temp-btree", what = what), None, 0.5);
            } else if n.op.starts_with("CORRELATED") {
                tip(Level::Info, Some(i), t!("plan-tip-sqlite-correlated"), None, 0.5);
            } else if n.kind == OpKind::FullScan
                && let Some(rows) = stats.and_then(|s| s.rows).filter(|r| *r >= 10_000.0)
            {
                tip(Level::Info, Some(i), t!("plan-tip-sqlite-scan", table = table.clone(), rows = fmt_num(rows)), None, 0.3);
            }
        }
    }

    // table statistics
    for st in &plan.tables {
        let node = plan.nodes.iter().position(|n| plan.stats_of(n).is_some_and(|s| s.name == st.name && s.schema == st.schema));
        let fix = Some(analyze_sql(d, Some(&st.schema), &st.name));
        // a small table barely needs statistics: the planner will not miss anyway
        if st.never_analyzed && st.live.or(st.rows).unwrap_or(0.0) >= 1000.0 {
            tip(Level::Warning, node, t!("plan-tip-never-analyzed", table = st.name.clone()), fix, 1.0);
        } else if let (Some(m), Some(live)) = (st.modified, st.live)
            && m >= 1000.0
            && m / live.max(1.0) >= 0.2
        {
            tip(Level::Info, node, t!("plan-tip-stale-stats", table = st.name.clone(), pct = pct(m, live.max(1.0))), fix, 0.5);
        }
        if let (Some(dead), Some(live)) = (st.dead, st.live)
            && dead >= 10_000.0
            && dead / (dead + live) >= 0.2
        {
            let fix = Some(format!("VACUUM {};", qualified(d, Some(&st.schema), &st.name)));
            tip(Level::Info, node, t!("plan-tip-dead-rows", table = st.name.clone(), pct = pct(dead, dead + live)), fix, 0.5);
        }
    }

    // total query time: JIT, triggers, cache
    if let (Some(jit), Some(total)) = (plan.jit_ms, total)
        && jit >= 50.0
        && jit / total >= 0.1
    {
        tip(Level::Warning, None, t!("plan-tip-jit", time = fmt_ms(jit), pct = pct(jit, total)), Some("SET jit = off;".into()), jit);
    }
    for tr in &plan.triggers {
        let Some(total) = total else { break };
        if tr.ms < 10.0 || tr.ms / total < 0.1 {
            continue;
        }
        let text = match &tr.constraint {
            Some(c) => t!("plan-tip-fk-trigger", name = c.clone(), time = fmt_ms(tr.ms), pct = pct(tr.ms, total)),
            None => t!("plan-tip-trigger", name = tr.name.clone(), time = fmt_ms(tr.ms), pct = pct(tr.ms, total)),
        };
        tip(if tr.constraint.is_some() { Level::Warning } else { Level::Info }, None, text, None, tr.ms);
    }
    if let Some(root) = plan.nodes.first()
        && let (Some(hit), Some(read)) = (root.hit, root.read)
        && read >= 1000.0
        && read / (hit + read) >= 0.2
    {
        tip(Level::Info, None, t!("plan-tip-cache", pct = pct(read, hit + read), size = fmt_pages(read)), None, 0.1);
    }

    out.sort_by(|a, b| b.level.cmp(&a.level).then(b.weight.total_cmp(&a.weight)));
    out
}

/// Columns of a SQLite temporary index: "AUTOMATIC COVERING INDEX (b=? AND c>?)" → b, c.
fn sqlite_auto_index_cols(op: &str) -> Vec<String> {
    let Some(open) = op.rfind('(') else { return Vec::new() };
    let inner = op[open + 1..].trim_end_matches(')');
    inner.split(" AND ").filter_map(|p| p.split(['=', '<', '>']).next()).map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
}

// ---------------------------------------------------------------- comparison

/// How each table is read in the two plans if the way changed: (table, before, after).
pub fn access_changes(before: &Plan, after: &Plan) -> Vec<(String, String, String)> {
    fn access(p: &Plan) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for n in &p.nodes {
            let Some(r) = &n.rel else { continue };
            // the index name is separate: `short_op` cuts it out of the operation name (MySQL: "… using idx (…)")
            let how = match &n.index {
                Some(ix) => format!("{} ({ix})", short_op(n)),
                None => short_op(n),
            };
            match out.iter_mut().find(|(t, _)| *t == r.name) {
                Some((_, h)) if !h.split(" + ").any(|x| x == how) => {
                    h.push_str(" + ");
                    h.push_str(&how);
                }
                Some(_) => {}
                None => out.push((r.name.clone(), how)),
            }
        }
        out
    }
    let (a, b) = (access(before), access(after));
    let mut out = Vec::new();
    for (t, how_a) in &a {
        let how_b = b.iter().find(|(x, _)| x == t).map(|(_, h)| h.clone()).unwrap_or_else(|| "—".into());
        if *how_a != how_b {
            out.push((t.clone(), how_a.clone(), how_b));
        }
    }
    for (t, how_b) in &b {
        if !a.iter().any(|(x, _)| x == t) {
            out.push((t.clone(), "—".into(), how_b.clone()));
        }
    }
    out
}

/// An operation without the table name: "Seq Scan", "Table scan", "SEARCH".
fn short_op(n: &Node) -> String {
    let op = n.op.as_str();
    let cut = [" on ", " using ", " USING ", " ("].iter().filter_map(|s| op.find(s)).min().unwrap_or(op.len());
    let op = &op[..cut];
    match &n.rel {
        Some(r) if op.ends_with(&format!(" {}", r.name)) || r.alias.as_ref().is_some_and(|a| op.ends_with(&format!(" {a}"))) => {
            op.rsplit_once(' ').map_or(op, |(a, _)| a).to_string()
        }
        _ => op.to_string(),
    }
}

/// A plain-words explanation of an operation (for the details panel).
pub fn op_help(n: &Node) -> Option<String> {
    let op = n.op.to_lowercase();
    let has = |s: &str| op.contains(s);
    Some(match () {
        _ if n.kind == OpKind::FullScan => t!("plan-op-full-scan"),
        _ if has("index only scan") || has("covering index") => t!("plan-op-index-only"),
        _ if has("bitmap index scan") => t!("plan-op-bitmap-index"),
        _ if has("bitmap heap scan") => t!("plan-op-bitmap-heap"),
        _ if has("automatic") && has("index") => t!("plan-op-auto-index"),
        _ if n.kind == OpKind::IndexScan => t!("plan-op-index-scan"),
        _ if has("nested loop") => t!("plan-op-nested-loop"),
        _ if has("hash") && has("join") => t!("plan-op-hash-join"),
        _ if has("merge") && has("join") => t!("plan-op-merge-join"),
        _ if op == "hash" => t!("plan-op-hash"),
        _ if n.kind == OpKind::Sort => t!("plan-op-sort"),
        _ if has("aggregate") || has("group") => t!("plan-op-aggregate"),
        _ if op.starts_with("limit") => t!("plan-op-limit"),
        _ if op.starts_with("gather") => t!("plan-op-gather"),
        _ if has("materialize") || has("temporary table") => t!("plan-op-materialize"),
        _ if op.starts_with("memoize") => t!("plan-op-memoize"),
        _ if op.starts_with("filter") => t!("plan-op-filter"),
        _ if op.starts_with("cte scan") => t!("plan-op-cte"),
        _ if matches!(op.as_str(), "insert" | "update" | "delete" | "merge") => t!("plan-op-modify"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PG_ANALYZE: &str = r#"[
      {
        "Plan": {
          "Node Type": "Sort", "Parallel Aware": false, "Startup Cost": 1210.5, "Total Cost": 1211.0,
          "Plan Rows": 20, "Plan Width": 40, "Actual Startup Time": 30.1, "Actual Total Time": 30.2,
          "Actual Rows": 2000, "Actual Loops": 1, "Sort Key": ["o.amount DESC"], "Sort Method": "external merge",
          "Sort Space Used": 4096, "Sort Space Type": "Disk", "Shared Hit Blocks": 100, "Shared Read Blocks": 900,
          "Temp Written Blocks": 512,
          "Plans": [
            {
              "Node Type": "Hash Join", "Parent Relationship": "Outer", "Parallel Aware": false, "Join Type": "Inner",
              "Total Cost": 1200.0, "Plan Rows": 20, "Actual Total Time": 25.0, "Actual Rows": 2000, "Actual Loops": 1,
              "Hash Cond": "(o.customer_id = c.id)", "Shared Hit Blocks": 100, "Shared Read Blocks": 900,
              "Plans": [
                {
                  "Node Type": "Seq Scan", "Parent Relationship": "Outer", "Relation Name": "orders", "Schema": "public",
                  "Alias": "o", "Total Cost": 1000.0, "Plan Rows": 2000, "Actual Total Time": 20.0, "Actual Rows": 2000,
                  "Actual Loops": 1, "Filter": "((o.status)::text = 'new'::text)", "Rows Removed by Filter": 98000,
                  "Shared Hit Blocks": 50, "Shared Read Blocks": 850
                },
                {
                  "Node Type": "Hash", "Parent Relationship": "Inner", "Total Cost": 30.0, "Plan Rows": 1000,
                  "Actual Total Time": 2.0, "Actual Rows": 1000, "Actual Loops": 1, "Hash Batches": 1,
                  "Shared Hit Blocks": 50, "Shared Read Blocks": 50,
                  "Plans": [
                    {
                      "Node Type": "Seq Scan", "Relation Name": "customers", "Schema": "public", "Alias": "c",
                      "Total Cost": 25.0, "Plan Rows": 1000, "Actual Total Time": 1.0, "Actual Rows": 1000,
                      "Actual Loops": 1, "Shared Hit Blocks": 50, "Shared Read Blocks": 50
                    }
                  ]
                }
              ]
            }
          ]
        },
        "Planning Time": 0.4,
        "Triggers": [],
        "Execution Time": 31.0
      }
    ]"#;

    fn stats(name: &str, cols: &[&str], indexes: &[(&str, &[&str])]) -> TableStats {
        TableStats {
            schema: "public".into(),
            name: name.into(),
            rows: Some(100_000.0),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            indexes: indexes
                .iter()
                .map(|(n, c)| IndexInfo { name: n.to_string(), columns: c.iter().map(|c| c.to_string()).collect(), unique: false, primary: false })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn postgres_tree_times_and_buffers() {
        let p = parse_pg(PG_ANALYZE, true).unwrap();
        assert_eq!(p.nodes.len(), 5);
        assert_eq!(p.nodes[0].op, "Sort");
        assert_eq!(p.nodes[1].op, "Hash Join");
        assert_eq!(p.nodes[2].rel, Some(Rel { schema: Some("public".into()), name: "orders".into(), alias: Some("o".into()) }));
        assert_eq!(p.nodes[2].kind, OpKind::FullScan);
        assert_eq!(p.nodes[4].depth, 3);
        assert_eq!(p.nodes[3].children, vec![4]);
        // self time: 30.2 − 25 for the sort, 25 − 20 − 2 for the join
        assert!((p.nodes[0].self_time.unwrap() - 5.2).abs() < 1e-9);
        assert!((p.nodes[1].self_time.unwrap() - 3.0).abs() < 1e-9);
        assert_eq!(p.nodes[2].removed, Some(98000.0));
        assert_eq!(p.nodes[0].self_read, Some(0.0));
        assert_eq!(p.execution_ms, Some(31.0));
        assert_eq!(p.nodes[0].prop("Sort Method"), Some("external merge"));
        assert_eq!(p.nodes[0].prop("Sort Key"), Some("o.amount DESC"));
    }

    #[test]
    fn postgres_tips_spill_filter_and_index() {
        let mut p = parse_pg(PG_ANALYZE, true).unwrap();
        p.tables =
            vec![stats("orders", &["id", "customer_id", "status", "amount"], &[("orders_pkey", &["id"])]), stats("customers", &["id", "name"], &[])];
        let tips = tips(&p);
        let sort = tips.iter().find(|t| t.node == Some(0)).expect("sort on disk");
        assert_eq!(sort.fix.as_deref(), Some("SET work_mem = '16MB';"));
        let scan = tips.iter().find(|t| t.node == Some(2)).expect("filter discarded almost everything");
        assert_eq!(scan.level, Level::Warning);
        assert_eq!(scan.fix.as_deref(), Some("CREATE INDEX CONCURRENTLY orders_status_idx ON public.orders (status);"));
        assert!(scan.text.contains("98"), "{}", scan.text);
        // an index on status already exists — do not propose it, say it was not chosen
        p.tables[0].indexes.push(IndexInfo { name: "orders_status".into(), columns: vec!["status".into()], unique: false, primary: false });
        let tips = super::tips(&p);
        let scan = tips.iter().find(|t| t.node == Some(2)).unwrap();
        assert_eq!(scan.fix, None);
        assert!(scan.text.contains("orders_status"), "{}", scan.text);
    }

    #[test]
    fn misestimate_reports_the_origin_only() {
        let raw = r#"[{"Plan": {"Node Type": "Nested Loop", "Join Type": "Inner", "Total Cost": 10, "Plan Rows": 1,
            "Actual Total Time": 50, "Actual Rows": 5000, "Actual Loops": 1,
            "Plans": [
              {"Node Type": "Seq Scan", "Relation Name": "a", "Alias": "a", "Plan Rows": 1, "Actual Rows": 5000, "Actual Loops": 1, "Actual Total Time": 5},
              {"Node Type": "Index Scan", "Relation Name": "b", "Alias": "b", "Index Name": "b_pkey", "Plan Rows": 1, "Actual Rows": 1, "Actual Loops": 5000, "Actual Total Time": 0.005}
            ]}, "Execution Time": 51}]"#;
        let p = parse_pg(raw, true).unwrap();
        let tips = tips(&p);
        let mis: Vec<_> =
            tips.iter().filter(|t| t.text.contains(&fmt_num(5000.0)) && t.fix.as_deref().is_some_and(|f| f.starts_with("ANALYZE"))).collect();
        assert_eq!(mis.len(), 1, "{tips:#?}");
        assert_eq!(mis[0].node, Some(1));
        assert_eq!(mis[0].fix.as_deref(), Some("ANALYZE a;"));
        // the inner node's time is over all 5000 loops
        assert!((p.nodes[2].time.unwrap() - 25.0).abs() < 1e-9);
    }

    #[test]
    fn parallel_nodes_divide_time_by_processes() {
        let raw = r#"[{"Plan": {"Node Type": "Gather", "Workers Planned": 2, "Workers Launched": 1, "Actual Total Time": 100, "Actual Rows": 10, "Actual Loops": 1, "Plan Rows": 10,
            "Plans": [{"Node Type": "Seq Scan", "Parallel Aware": true, "Relation Name": "t", "Actual Total Time": 90, "Actual Rows": 5, "Actual Loops": 2, "Plan Rows": 5}]},
            "Execution Time": 101}]"#;
        let p = parse_pg(raw, true).unwrap();
        assert_eq!(p.nodes[1].op, "Parallel Seq Scan");
        assert!((p.nodes[1].time.unwrap() - 90.0).abs() < 1e-9);
        assert!((p.nodes[0].self_time.unwrap() - 10.0).abs() < 1e-9);
        assert!(tips(&p).iter().any(|t| t.text.contains('2') && t.text.contains('1') && t.node == Some(0)));
    }

    const MY_TREE: &str = "-> Sort: o.amount DESC  (cost=110 rows=100) (actual time=5.1..5.2 rows=50 loops=1)
    -> Filter: (o.amount > 100)  (cost=10.25 rows=33.3) (actual time=0.045..4.9 rows=50 loops=1)
        -> Table scan on o  (cost=10.25 rows=100000) (actual time=0.04..4.0 rows=100000 loops=1)
    -> Index lookup on c using idx_name (name='x')  (cost=0.35 rows=1) (never executed)
";

    #[test]
    fn mysql_tree() {
        let mut p = parse_my_tree(MY_TREE, true).unwrap();
        assert_eq!(p.nodes.len(), 4);
        assert_eq!(p.nodes[0].op, "Sort: o.amount DESC");
        assert_eq!(p.nodes[1].children, vec![2]);
        assert_eq!(p.nodes[3].parent, Some(0));
        assert_eq!(p.nodes[2].kind, OpKind::FullScan);
        assert_eq!(p.nodes[2].rel.as_ref().map(|r| r.name.as_str()), Some("o"));
        assert_eq!(p.nodes[3].index.as_deref(), Some("idx_name"));
        assert!(p.nodes[3].never_executed);
        assert_eq!(p.nodes[2].filter.as_deref(), Some("(o.amount > 100)"));
        assert_eq!(p.nodes[2].removed, Some(99950.0));
        assert_eq!(p.nodes[1].cost, Some(10.25));
        assert!((p.nodes[0].self_time.unwrap() - 0.3).abs() < 1e-9);
        // query alias → real table
        resolve_rels(&mut p, "SELECT * FROM shop.orders o JOIN customers AS c ON c.id = o.customer_id WHERE o.amount > 100 ORDER BY o.amount DESC");
        assert_eq!(p.nodes[2].rel, Some(Rel { schema: Some("shop".into()), name: "orders".into(), alias: Some("o".into()) }));
        assert_eq!(p.nodes[3].rel.as_ref().map(|r| r.name.as_str()), Some("customers"));
        p.tables = vec![TableStats { schema: "shop".into(), ..stats("orders", &["id", "amount"], &[]) }];
        let tips = tips(&p);
        let scan = tips.iter().find(|t| t.node == Some(2)).expect("tip for the table read");
        assert_eq!(scan.fix.as_deref(), Some("CREATE INDEX orders_amount_idx ON shop.orders (amount);"));
    }

    #[test]
    fn mysql_filter_misestimate_suggests_a_histogram() {
        let raw = "-> Nested loop inner join  (cost=2695 rows=1979) (actual time=1.31..4.09 rows=200 loops=1)
    -> Filter: ((o.`status` = 'new') and (o.customer_id is not null))  (cost=2003 rows=19785) (actual time=0.76..3.43 rows=200 loops=1)
        -> Table scan on o  (cost=2003 rows=19785) (actual time=0.138..1.96 rows=20000 loops=1)
    -> Single-row index lookup on c using PRIMARY (id=o.customer_id)  (cost=0.25 rows=1) (actual time=0.0005..0.0005 rows=1 loops=200)
";
        let mut p = parse_my_tree(raw, true).unwrap();
        resolve_rels(&mut p, "SELECT * FROM shop.orders o JOIN customers c ON c.id = o.customer_id WHERE o.status = 'new'");
        p.tables = vec![TableStats { schema: "shop".into(), ..stats("orders", &["id", "customer_id", "status"], &[]) }];
        let tips = tips(&p);
        let mis = tips.iter().find(|t| t.node == Some(1)).expect("filter estimate error");
        assert_eq!(mis.fix.as_deref(), Some("ANALYZE TABLE shop.orders UPDATE HISTOGRAM ON status;"));
        // root without a join above: the estimate error no longer matters
        let root = r#"[{"Plan": {"Node Type": "Aggregate", "Strategy": "Hashed", "Plan Rows": 200, "Actual Rows": 2, "Actual Loops": 1, "Actual Total Time": 5,
            "Plans": [{"Node Type": "Seq Scan", "Relation Name": "t", "Plan Rows": 20000, "Actual Rows": 20000, "Actual Loops": 1, "Actual Total Time": 1}]}}]"#;
        assert!(super::tips(&parse_pg(root, true).unwrap()).is_empty());
    }

    #[test]
    fn mysql_tree_estimate_only() {
        let p = parse_my_tree("-> Filter: (t.a = 5)  (cost=1.25e+6 rows=1000)\n    -> Table scan on t  (cost=1.25e+6 rows=1e+6)\n", false).unwrap();
        assert_eq!(p.nodes[1].est_rows, Some(1e6));
        assert_eq!(p.nodes[1].time, None);
        assert_eq!(p.nodes[1].filter.as_deref(), Some("(t.a = 5)"));
    }

    #[test]
    fn mariadb_analyze_json() {
        let raw = r#"{
          "query_block": {
            "select_id": 1, "r_loops": 1, "r_total_time_ms": 12.5,
            "filesort": {
              "sort_key": "o.amount desc", "r_loops": 1, "r_total_time_ms": 12.0,
              "temporary_table": {
                "nested_loop": [
                  {"table": {"table_name": "o", "access_type": "ALL", "r_loops": 1, "rows": 100000, "r_rows": 100000,
                    "r_table_time_ms": 8.0, "r_other_time_ms": 2.0, "filtered": 100, "r_filtered": 0.05,
                    "attached_condition": "o.amount > 100"}},
                  {"table": {"table_name": "c", "access_type": "eq_ref", "key": "PRIMARY", "r_loops": 50, "rows": 1, "r_rows": 1,
                    "r_table_time_ms": 0.5, "filtered": 100, "r_filtered": 100}}
                ]
              }
            }
          }
        }"#;
        let p = parse_my_json(raw, true).unwrap();
        let ops: Vec<&str> = p.nodes.iter().map(|n| n.op.as_str()).collect();
        assert_eq!(ops, ["SELECT #1", "Sort (filesort)", "Temporary table", "Nested loop", "Table scan on o", "Single-row index lookup on c"]);
        assert_eq!(p.nodes[4].kind, OpKind::FullScan);
        assert_eq!(p.nodes[4].time, Some(10.0));
        assert!((p.nodes[4].removed.unwrap() - 99950.0).abs() < 1e-6);
        assert_eq!(p.nodes[5].index.as_deref(), Some("PRIMARY"));
        assert_eq!(p.execution_ms, Some(12.5));
    }

    #[test]
    fn mysql57_estimate_json() {
        let raw = r#"{"query_block": {"select_id": 1, "cost_info": {"query_cost": "21.25"},
            "table": {"table_name": "orders", "access_type": "ALL", "rows_examined_per_scan": 100, "rows_produced_per_join": 33,
              "filtered": "33.33", "cost_info": {"read_cost": "1.0", "eval_cost": "6.6", "prefix_cost": "21.25"},
              "used_columns": ["id", "amount"], "attached_condition": "(`shop`.`orders`.`amount` > 100)"}}}"#;
        let p = parse_my_json(raw, false).unwrap();
        assert_eq!(p.nodes.len(), 2);
        assert_eq!(p.nodes[0].cost, Some(21.25));
        assert_eq!(p.nodes[1].est_rows, Some(100.0));
        assert_eq!(p.nodes[1].prop("used_columns"), Some("id, amount"));
        assert_eq!(
            filter_columns(p.nodes[1].filter.as_deref().unwrap(), Dialect::MySql, &["id".into(), "amount".into()], &["orders".into()]),
            ["amount"]
        );
    }

    #[test]
    fn sqlite_plan() {
        let rows = vec![
            (2, 0, "SCAN o".to_string()),
            (5, 0, "SEARCH c USING AUTOMATIC COVERING INDEX (id=?)".to_string()),
            (9, 0, "USE TEMP B-TREE FOR ORDER BY".to_string()),
        ];
        let mut p = parse_sqlite(&rows).unwrap();
        assert_eq!(p.nodes[0].kind, OpKind::FullScan);
        assert_eq!(p.nodes[1].kind, OpKind::IndexScan);
        assert_eq!(p.nodes[2].kind, OpKind::Sort);
        assert!(p.raw.contains("SCAN o"));
        resolve_rels(&mut p, "select * from orders o join customers c on c.id = o.customer_id order by o.amount");
        assert_eq!(p.nodes[1].rel.as_ref().map(|r| r.name.as_str()), Some("customers"));
        let tips = tips(&p);
        assert_eq!(tips[0].fix.as_deref(), Some("CREATE INDEX customers_id_idx ON customers (id);"));
        assert!(tips.iter().any(|t| t.node == Some(2)));
    }

    #[test]
    fn columns_from_conditions() {
        let cols: Vec<String> = ["status", "customer_id", "amount", "created_at", "Email"].iter().map(|s| s.to_string()).collect();
        let pg = |e: &str| filter_columns(e, Dialect::Postgres, &cols, &["o".into(), "orders".into()]);
        assert_eq!(pg("((status)::text = 'new'::text)"), ["status"]);
        assert_eq!(pg("((amount > '100'::numeric) AND (customer_id = 42))"), ["customer_id", "amount"]);
        assert_eq!(pg("(lower((status)::text) = 'x'::text)"), Vec::<String>::new());
        assert_eq!(pg("((status = 'a') OR (status = 'b'))"), Vec::<String>::new());
        assert_eq!(pg("(o.customer_id = c.id)"), ["customer_id"]);
        assert_eq!(pg("(c.id = o.customer_id)"), ["customer_id"]);
        assert_eq!(pg("(\"Email\" = 'a@b')"), ["Email"]);
        assert_eq!(pg("(created_at >= '2024-01-01'::date)"), ["created_at"]);
        assert_eq!(pg("(100 < amount)"), ["amount"]);
        assert_eq!(filter_columns("((o.`status` = 'new') and (o.customer_id is not null))", Dialect::MySql, &cols, &["o".into()]), ["status"]);
        assert_eq!(pg("(customer_id IS NULL)"), ["customer_id"]);
        assert_eq!(pg("(customer_id = ANY ('{1,2}'::integer[]))"), ["customer_id"]);
    }

    #[test]
    fn explain_prefix_is_stripped() {
        let d = Dialect::Postgres;
        assert_eq!(strip_explain("EXPLAIN ANALYZE SELECT 1", d), "SELECT 1");
        assert_eq!(strip_explain("explain (analyze, buffers) select 1", d), "select 1");
        assert_eq!(strip_explain("EXPLAIN FORMAT=JSON SELECT 1", Dialect::MySql), "SELECT 1");
        assert_eq!(strip_explain("EXPLAIN FORMAT = TREE SELECT 1", Dialect::MySql), "SELECT 1");
        assert_eq!(strip_explain("EXPLAIN QUERY PLAN SELECT 1", Dialect::Sqlite), "SELECT 1");
        assert_eq!(strip_explain("ANALYZE orders", d), "ANALYZE orders");
        assert_eq!(strip_explain("SELECT 1", d), "SELECT 1");
    }

    #[test]
    fn read_queries() {
        let d = Dialect::MySql;
        assert!(is_read_query("SELECT * FROM t WHERE a = 'delete'", d));
        assert!(is_read_query("WITH x AS (SELECT 1) SELECT * FROM x", d));
        assert!(!is_read_query("UPDATE t SET a = 1", d));
        assert!(!is_read_query("WITH x AS (SELECT 1) DELETE FROM t", d));
        assert!(!is_read_query("SELECT * FROM t FOR UPDATE", d));
        assert!(!is_read_query("SELECT 1 INTO @x", d));
    }

    #[test]
    fn plan_comparison() {
        let before = parse_pg(PG_ANALYZE, true).unwrap();
        let mut after = before.clone();
        after.nodes[2].op = "Index Scan".into();
        after.nodes[2].index = Some("orders_status_idx".into());
        let ch = access_changes(&before, &after);
        assert_eq!(ch, vec![("orders".to_string(), "Seq Scan".to_string(), "Index Scan (orders_status_idx)".to_string())]);
    }

    #[test]
    fn human_numbers() {
        let (sep, th) = (t!("decimal-separator"), t!("thousands-separator"));
        assert_eq!(fmt_num(1234567.0), format!("1{th}234{th}567"));
        assert_eq!(fmt_num(12.5), format!("12{sep}5"));
        assert_eq!(fmt_num(0.25), format!("0{sep}25"));
        assert_eq!(fmt_num(100.4), "100");
        assert_eq!(work_mem_mb(4096.0), 16);
        assert_eq!(work_mem_mb(40_000.0), 128);
    }
}

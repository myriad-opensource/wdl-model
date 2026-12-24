//! Call execution graph for a single workflow. Mirrors Java `WdlWorkflowDag`.
//!
//! Each node is one `call` in the workflow, including calls nested in `scatter`
//! and `if` blocks. An edge records that a call cannot start until another call
//! has finished. A call depends on:
//!
//! - every call named in its `after` clauses;
//! - every call its input expressions reference, either directly (`a.out`,
//!   `a`) or through declarations and scatter variables, followed
//!   transitively;
//! - every call referenced by an enclosing scatter collection or `if` /
//!   `else if` condition, since those must be evaluated before the call can be
//!   scheduled at all.
//!
//! Java documents the last rule but does not implement it, and it does not
//! follow declarations or scatter variables, or look inside map, pair, object,
//! or struct literals, so it reports no edge for `Int n = a.out` followed by
//! `call b { x = n }`. This implementation also differs from Java in two
//! observable ways: topological order is stable (ready calls are taken in
//! source order, where Java uses hash order), and calls sharing an alias are
//! kept as distinct nodes rather than one replacing the other. WDL 1.3 allows
//! such calls in mutually exclusive `if`/`else` branches, and a reference to
//! the shared name depends on all of them.

use std::collections::{BTreeSet, HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};

use crate::definitions::{WdlWorkflow, WdlWorkflowElement};
use crate::expressions::{
    WdlExpression, WdlStringComponent, WdlStringLiteral, WdlStringPlaceholderOption,
};
use crate::sections::InputDeclaration;
use crate::statements::{WdlCall, WdlStatement};

/// One call in the graph.
#[derive(Debug, Clone)]
pub struct DagNode<'a> {
    call_alias: String,
    call: &'a WdlCall,
}

impl<'a> DagNode<'a> {
    /// The call's alias, or the last segment of its target path if it has none.
    pub fn call_alias(&self) -> &str {
        &self.call_alias
    }

    /// The underlying call statement.
    pub fn call(&self) -> &'a WdlCall {
        self.call
    }
}

/// Execution dependency graph of the calls in one workflow.
#[derive(Debug, Clone)]
pub struct WdlWorkflowDag<'a> {
    nodes: Vec<DagNode<'a>>,
    dependencies: IndexMap<String, IndexSet<String>>,
    topological_order: Vec<usize>,
    cycles: Vec<Vec<String>>,
}

impl<'a> WdlWorkflowDag<'a> {
    /// Builds the graph for `workflow`.
    pub fn build(workflow: &'a WdlWorkflow) -> Self {
        let mut collector = Collector::default();
        collector.workflow_elements(&workflow.elements, &[]);

        let aliases: HashSet<&str> = collector.calls.iter().map(|c| c.alias.as_str()).collect();
        let mut resolver = Resolver {
            aliases: &aliases,
            declaration_sites: &collector.declaration_sites,
            declarations: &collector.declarations,
            memo: HashMap::new(),
            in_progress: Vec::new(),
            cycle_depth: None,
        };
        let node_deps: Vec<IndexSet<String>> = collector
            .calls
            .iter()
            .map(|site| resolver.call_deps(site))
            .collect();

        let nodes: Vec<DagNode<'a>> = collector
            .calls
            .iter()
            .map(|site| DagNode {
                call_alias: site.alias.clone(),
                call: site.call,
            })
            .collect();

        let mut dependencies: IndexMap<String, IndexSet<String>> = IndexMap::new();
        for (node, deps) in nodes.iter().zip(&node_deps) {
            dependencies
                .entry(node.call_alias.clone())
                .or_default()
                .extend(deps.iter().cloned());
        }

        let mut by_alias: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            by_alias.entry(&node.call_alias).or_default().push(i);
        }
        let edges: Vec<Vec<usize>> = node_deps
            .iter()
            .map(|deps| {
                deps.iter()
                    .flat_map(|alias| by_alias[alias.as_str()].iter().copied())
                    .collect::<IndexSet<usize>>()
                    .into_iter()
                    .collect()
            })
            .collect();

        let topological_order = topological_sort(&edges);
        let cycles = find_cycles(&edges, &topological_order)
            .into_iter()
            .map(|cycle| {
                cycle
                    .into_iter()
                    .map(|i| nodes[i].call_alias.clone())
                    .collect()
            })
            .collect();

        Self {
            nodes,
            dependencies,
            topological_order,
            cycles,
        }
    }

    /// All calls, in source order.
    pub fn nodes(&self) -> &[DagNode<'a>] {
        &self.nodes
    }

    /// For each call alias, the aliases of the calls that must finish before it
    /// starts. Calls sharing an alias share one entry holding the union of
    /// their dependencies.
    pub fn dependencies(&self) -> &IndexMap<String, IndexSet<String>> {
        &self.dependencies
    }

    /// Calls in an order where each call follows everything it depends on.
    /// Calls on or downstream of a cycle are omitted. Among calls that are
    /// ready at the same time, source order is kept, so a workflow whose
    /// source order is already valid comes back unchanged.
    pub fn topological_order(&self) -> impl Iterator<Item = &DagNode<'a>> + '_ {
        self.topological_order.iter().map(|&i| &self.nodes[i])
    }

    /// `true` when no dependency cycles exist.
    pub fn is_acyclic(&self) -> bool {
        self.cycles.is_empty()
    }

    /// Each detected cycle as a list of call aliases, where every element
    /// depends on the next and the last depends on the first.
    pub fn cycles(&self) -> &[Vec<String>] {
        &self.cycles
    }
}

// ─── Collection ──────────────────────────────────────────────────────────────

/// A block enclosing a call or declaration.
#[derive(Debug, Clone)]
enum Frame<'a> {
    Scatter {
        id: usize,
        variable: &'a str,
        collection: &'a WdlExpression,
    },
    /// Conditions evaluated before entering a branch: the `if` condition plus,
    /// for an `else if` or `else` branch, every condition before it.
    Branch {
        id: usize,
        conditional_id: usize,
        conditions: Vec<&'a WdlExpression>,
    },
}

impl Frame<'_> {
    fn id(&self) -> usize {
        match self {
            Frame::Scatter { id, .. } | Frame::Branch { id, .. } => *id,
        }
    }
}

fn scope_is_prefix(prefix: &[Frame<'_>], scope: &[Frame<'_>]) -> bool {
    prefix.len() <= scope.len() && prefix.iter().zip(scope).all(|(a, b)| a.id() == b.id())
}

/// Whether two scopes diverge into different branches of the same conditional.
fn scopes_mutually_exclusive(a: &[Frame<'_>], b: &[Frame<'_>]) -> bool {
    for (fa, fb) in a.iter().zip(b) {
        if fa.id() == fb.id() {
            continue;
        }
        return matches!(
            (fa, fb),
            (
                Frame::Branch {
                    conditional_id: ca,
                    ..
                },
                Frame::Branch {
                    conditional_id: cb,
                    ..
                }
            ) if ca == cb
        );
    }
    false
}

struct CallSite<'a> {
    alias: String,
    call: &'a WdlCall,
    scope: Vec<Frame<'a>>,
}

struct DeclarationSite<'a> {
    expression: Option<&'a WdlExpression>,
    scope: Vec<Frame<'a>>,
}

#[derive(Default)]
struct Collector<'a> {
    calls: Vec<CallSite<'a>>,
    declaration_sites: Vec<DeclarationSite<'a>>,
    declarations: HashMap<&'a str, Vec<usize>>,
    next_id: usize,
}

impl<'a> Collector<'a> {
    fn fresh_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    fn workflow_elements(&mut self, elements: &'a [WdlWorkflowElement], scope: &[Frame<'a>]) {
        for element in elements {
            match element {
                WdlWorkflowElement::Input(input) => {
                    for declaration in &input.elements {
                        match declaration {
                            InputDeclaration::Unbound(d) => self.declaration(&d.name, None, scope),
                            InputDeclaration::Bound(d) => {
                                self.declaration(&d.name, Some(&d.expression), scope)
                            }
                        }
                    }
                }
                WdlWorkflowElement::Call(call) => self.call(call, scope),
                WdlWorkflowElement::Scatter(scatter) => self.scatter(
                    &scatter.name,
                    &scatter.collection,
                    &scatter.statements,
                    scope,
                ),
                WdlWorkflowElement::Conditional(conditional) => self.conditional(
                    &conditional.condition,
                    &conditional.then_statements,
                    conditional
                        .else_ifs
                        .iter()
                        .map(|e| (&e.condition, e.then_statements.as_slice())),
                    &conditional.else_statements,
                    scope,
                ),
                WdlWorkflowElement::Declaration(d) => self.declaration(&d.name, None, scope),
                WdlWorkflowElement::BoundDeclaration(d) => {
                    self.declaration(&d.name, Some(&d.expression), scope)
                }
                WdlWorkflowElement::Output(_)
                | WdlWorkflowElement::Hints(_)
                | WdlWorkflowElement::Meta(_)
                | WdlWorkflowElement::ParameterMeta(_) => {}
            }
        }
    }

    fn statements(&mut self, statements: &'a [WdlStatement], scope: &[Frame<'a>]) {
        for statement in statements {
            match statement {
                WdlStatement::Call(call) => self.call(call, scope),
                WdlStatement::Scatter(scatter) => self.scatter(
                    &scatter.name,
                    &scatter.collection,
                    &scatter.statements,
                    scope,
                ),
                WdlStatement::Conditional(conditional) => self.conditional(
                    &conditional.condition,
                    &conditional.then_statements,
                    conditional
                        .else_ifs
                        .iter()
                        .map(|e| (&e.condition, e.then_statements.as_slice())),
                    &conditional.else_statements,
                    scope,
                ),
                WdlStatement::Declaration(d) => self.declaration(&d.name, None, scope),
                WdlStatement::BoundDeclaration(d) => {
                    self.declaration(&d.name, Some(&d.expression), scope)
                }
            }
        }
    }

    fn call(&mut self, call: &'a WdlCall, scope: &[Frame<'a>]) {
        let alias = call
            .alias
            .clone()
            .filter(|a| !a.trim().is_empty())
            .or_else(|| call.target_path.last().cloned())
            .unwrap_or_default();
        self.calls.push(CallSite {
            alias,
            call,
            scope: scope.to_vec(),
        });
    }

    fn declaration(
        &mut self,
        name: &'a str,
        expression: Option<&'a WdlExpression>,
        scope: &[Frame<'a>],
    ) {
        let site_id = self.declaration_sites.len();
        self.declaration_sites.push(DeclarationSite {
            expression,
            scope: scope.to_vec(),
        });
        self.declarations.entry(name).or_default().push(site_id);
    }

    fn scatter(
        &mut self,
        variable: &'a str,
        collection: &'a WdlExpression,
        body: &'a [WdlStatement],
        scope: &[Frame<'a>],
    ) {
        let mut inner = scope.to_vec();
        inner.push(Frame::Scatter {
            id: self.fresh_id(),
            variable,
            collection,
        });
        self.statements(body, &inner);
    }

    fn conditional(
        &mut self,
        condition: &'a WdlExpression,
        then_statements: &'a [WdlStatement],
        else_ifs: impl Iterator<Item = (&'a WdlExpression, &'a [WdlStatement])>,
        else_statements: &'a [WdlStatement],
        scope: &[Frame<'a>],
    ) {
        let conditional_id = self.fresh_id();
        let mut conditions = vec![condition];
        self.branch(conditional_id, &conditions, then_statements, scope);
        for (else_if_condition, body) in else_ifs {
            conditions.push(else_if_condition);
            self.branch(conditional_id, &conditions, body, scope);
        }
        self.branch(conditional_id, &conditions, else_statements, scope);
    }

    fn branch(
        &mut self,
        conditional_id: usize,
        conditions: &[&'a WdlExpression],
        body: &'a [WdlStatement],
        scope: &[Frame<'a>],
    ) {
        let mut inner = scope.to_vec();
        inner.push(Frame::Branch {
            id: self.fresh_id(),
            conditional_id,
            conditions: conditions.to_vec(),
        });
        self.statements(body, &inner);
    }
}

// ─── Dependency resolution ───────────────────────────────────────────────────

struct Resolver<'c, 'a> {
    aliases: &'c HashSet<&'c str>,
    declaration_sites: &'c [DeclarationSite<'a>],
    declarations: &'c HashMap<&'a str, Vec<usize>>,
    memo: HashMap<usize, IndexSet<String>>,
    in_progress: Vec<usize>,
    /// Shallowest `in_progress` index hit by a back-edge within the active
    /// `declaration_site` call; frames deeper than this hold partial results
    /// and must not be memoized.
    cycle_depth: Option<usize>,
}

impl<'a> Resolver<'_, 'a> {
    fn call_deps(&mut self, site: &CallSite<'a>) -> IndexSet<String> {
        let mut out = IndexSet::new();
        for after in &site.call.after_dependencies {
            if self.aliases.contains(after.as_str()) {
                out.insert(after.clone());
            }
        }
        for input in &site.call.inputs {
            match &input.value {
                Some(value) => self.expression(value, &site.scope, &mut out),
                // `call t { x }` is shorthand for `call t { x = x }`.
                None => self.name(&input.key, &site.scope, &mut out),
            }
        }
        self.scope(&site.scope, &mut out);
        out
    }

    /// Calls referenced by the scatter collections and branch conditions that
    /// enclose an item at `scope`, each evaluated in its own enclosing scope.
    fn scope(&mut self, scope: &[Frame<'a>], out: &mut IndexSet<String>) {
        for (depth, frame) in scope.iter().enumerate() {
            let outer = &scope[..depth];
            match frame {
                Frame::Scatter { collection, .. } => self.expression(collection, outer, out),
                Frame::Branch { conditions, .. } => {
                    for condition in conditions {
                        self.expression(condition, outer, out);
                    }
                }
            }
        }
    }

    fn name(&mut self, name: &'a str, scope: &[Frame<'a>], out: &mut IndexSet<String>) {
        let scatter = scope
            .iter()
            .enumerate()
            .rev()
            .find_map(|(depth, frame)| match frame {
                Frame::Scatter {
                    variable,
                    collection,
                    ..
                } if *variable == name => Some((depth, *collection)),
                _ => None,
            });
        if let Some((depth, collection)) = scatter {
            self.expression(collection, &scope[..depth], out);
        } else if self.aliases.contains(name) {
            out.insert(name.to_string());
        } else if let Some(site_ids) = self.declarations.get(name) {
            let enclosing_depth = site_ids
                .iter()
                .filter(|&&id| scope_is_prefix(&self.declaration_sites[id].scope, scope))
                .map(|&id| self.declaration_sites[id].scope.len())
                .max();
            for &site_id in site_ids {
                let site_scope = &self.declaration_sites[site_id].scope;
                let visible = match enclosing_depth {
                    Some(depth) => site_scope.len() == depth && scope_is_prefix(site_scope, scope),
                    None => !scopes_mutually_exclusive(site_scope, scope),
                };
                if visible {
                    let deps = self.declaration_site(site_id);
                    out.extend(deps);
                }
            }
        }
    }

    fn declaration_site(&mut self, site_id: usize) -> IndexSet<String> {
        if let Some(deps) = self.memo.get(&site_id) {
            return deps.clone();
        }
        // A declaration that refers back to itself is invalid WDL; stop rather
        // than recurse forever, and record the cycle target so intermediate
        // frames do not cache incomplete results.
        if let Some(pos) = self.in_progress.iter().position(|&id| id == site_id) {
            self.cycle_depth = Some(self.cycle_depth.map_or(pos, |d| d.min(pos)));
            return IndexSet::new();
        }
        let my_depth = self.in_progress.len();
        let saved_cycle_depth = self.cycle_depth.take();
        self.in_progress.push(site_id);

        let site = &self.declaration_sites[site_id];
        let mut deps = IndexSet::new();
        if let Some(expression) = site.expression {
            self.expression(expression, &site.scope, &mut deps);
        }
        self.scope(&site.scope, &mut deps);

        self.in_progress.pop();
        let child_cycle_depth = self.cycle_depth.take();
        let incomplete = child_cycle_depth.is_some_and(|d| d < my_depth);
        self.cycle_depth = match (
            saved_cycle_depth,
            child_cycle_depth.filter(|&d| d < my_depth),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if !incomplete {
            self.memo.insert(site_id, deps.clone());
        }
        deps
    }

    fn expression(
        &mut self,
        expression: &'a WdlExpression,
        scope: &[Frame<'a>],
        out: &mut IndexSet<String>,
    ) {
        match expression {
            WdlExpression::BoolLit(_)
            | WdlExpression::IntLit(_)
            | WdlExpression::FloatLit(_)
            | WdlExpression::NullLit => {}
            WdlExpression::StrLit(literal) => self.string(literal, scope, out),
            WdlExpression::ArrayLit(array) => {
                for entry in &array.entries {
                    self.expression(entry, scope, out);
                }
            }
            WdlExpression::MapLit(map) => {
                for entry in &map.entries {
                    self.expression(&entry.key, scope, out);
                    if let Some(value) = &entry.value {
                        self.expression(value, scope, out);
                    }
                }
            }
            WdlExpression::ObjLit(object) => {
                for value in object.entries.iter().filter_map(|e| e.value.as_ref()) {
                    self.expression(value, scope, out);
                }
            }
            WdlExpression::StructLit(literal) => {
                for value in literal.entries.iter().filter_map(|e| e.value.as_ref()) {
                    self.expression(value, scope, out);
                }
            }
            WdlExpression::PairLit(pair) => {
                self.expression(&pair.left, scope, out);
                self.expression(&pair.right, scope, out);
            }
            WdlExpression::Variable(name) => self.name(name, scope, out),
            WdlExpression::BinaryOp(op) => {
                self.expression(&op.left, scope, out);
                self.expression(&op.right, scope, out);
            }
            WdlExpression::UnaryOp(op) => self.expression(&op.operand, scope, out),
            WdlExpression::TernaryOp(op) => {
                self.expression(&op.condition, scope, out);
                self.expression(&op.true_value, scope, out);
                self.expression(&op.false_value, scope, out);
            }
            WdlExpression::FuncOp(op) => {
                for argument in &op.arguments {
                    self.expression(argument, scope, out);
                }
            }
            WdlExpression::IdxOp(op) => {
                self.expression(&op.target, scope, out);
                self.expression(&op.index, scope, out);
            }
            WdlExpression::MemberOp(op) => self.expression(&op.target, scope, out),
        }
    }

    fn string(
        &mut self,
        literal: &'a WdlStringLiteral,
        scope: &[Frame<'a>],
        out: &mut IndexSet<String>,
    ) {
        for component in &literal.components {
            match component {
                WdlStringComponent::Placeholder {
                    option, expression, ..
                } => {
                    self.expression(expression, scope, out);
                    match option.as_deref() {
                        Some(WdlStringPlaceholderOption::Sep(s))
                        | Some(WdlStringPlaceholderOption::Default(s)) => {
                            self.string(s, scope, out)
                        }
                        Some(WdlStringPlaceholderOption::TrueFalse {
                            true_value,
                            false_value,
                        })
                        | Some(WdlStringPlaceholderOption::FalseTrue {
                            false_value,
                            true_value,
                        }) => {
                            self.string(true_value, scope, out);
                            self.string(false_value, scope, out);
                        }
                        None => {}
                    }
                }
                WdlStringComponent::Text(_)
                | WdlStringComponent::Escape(_)
                | WdlStringComponent::Special(_) => {}
            }
        }
    }
}

// ─── Ordering and cycles ─────────────────────────────────────────────────────

/// Kahn's algorithm over `edges[i]` = the nodes `i` depends on, taking the
/// lowest-index ready node each step.
fn topological_sort(edges: &[Vec<usize>]) -> Vec<usize> {
    let mut in_degree: Vec<usize> = edges.iter().map(Vec::len).collect();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
    for (node, deps) in edges.iter().enumerate() {
        for &dep in deps {
            dependents[dep].push(node);
        }
    }
    let mut ready: BTreeSet<usize> = (0..edges.len()).filter(|&i| in_degree[i] == 0).collect();
    let mut order = Vec::with_capacity(edges.len());
    while let Some(node) = ready.pop_first() {
        order.push(node);
        for &dependent in &dependents[node] {
            in_degree[dependent] -= 1;
            if in_degree[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    order
}

/// Depth-first search over the nodes left out of `sorted`, in index order,
/// recording the stack segment each time an edge leads back into the stack.
fn find_cycles(edges: &[Vec<usize>], sorted: &[usize]) -> Vec<Vec<usize>> {
    struct Search<'e> {
        edges: &'e [Vec<usize>],
        remaining: Vec<bool>,
        visited: Vec<bool>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        cycles: Vec<Vec<usize>>,
    }

    impl Search<'_> {
        fn visit(&mut self, node: usize) {
            self.visited[node] = true;
            self.on_stack[node] = true;
            self.stack.push(node);
            for &dep in &self.edges[node] {
                if !self.remaining[dep] {
                    continue;
                }
                if self.on_stack[dep] {
                    let start = self.stack.iter().position(|&n| n == dep).unwrap_or(0);
                    self.cycles.push(self.stack[start..].to_vec());
                } else if !self.visited[dep] {
                    self.visit(dep);
                }
            }
            self.stack.pop();
            self.on_stack[node] = false;
        }
    }

    let n = edges.len();
    let mut remaining = vec![true; n];
    for &node in sorted {
        remaining[node] = false;
    }
    let mut search = Search {
        edges,
        remaining,
        visited: vec![false; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        cycles: Vec::new(),
    };
    for node in 0..n {
        if search.remaining[node] && !search.visited[node] {
            search.visit(node);
        }
    }
    search.cycles
}

//! Workflow call DAG (`wdl_model::dag`).
//!
//! No implementation in this repository had DAG tests before these, so they
//! pin the intended contract. Cases marked "Java misses" were measured against
//! Java's `WdlWorkflowDag`, which reports no edge for them.

use rstest::rstest;
use wdl_model::dag::WdlWorkflowDag;
use wdl_model::loader::load_from_str;

const PRELUDE: &str = r#"struct S {
  Int f
}

task t {
  input {
    Int x = 0
    Array[Int] xs = []
    String s = ""
  }
  command <<< >>>
  output {
    Int out = 1
    Array[Int] outarr = [1]
    Boolean flag = true
  }
}

"#;

/// Owned snapshot of a DAG, so tests don't need to keep the document alive.
#[derive(Debug)]
struct Dag {
    nodes: Vec<String>,
    deps: Vec<(String, Vec<String>)>,
    order: Vec<String>,
    cycles: Vec<Vec<String>>,
    acyclic: bool,
}

impl Dag {
    fn deps_of(&self, alias: &str) -> Vec<&str> {
        self.deps
            .iter()
            .find(|(a, _)| a == alias)
            .unwrap_or_else(|| panic!("no node '{alias}' in {:?}", self.deps))
            .1
            .iter()
            .map(String::as_str)
            .collect()
    }

    fn order(&self) -> Vec<&str> {
        self.order.iter().map(String::as_str).collect()
    }
}

fn dag_of_source(src: &str) -> Dag {
    let doc = load_from_str(src).unwrap_or_else(|e| panic!("parse failed: {e}\n{src}"));
    let workflow = doc.workflows().next().expect("one workflow");
    let dag = WdlWorkflowDag::build(workflow);
    Dag {
        nodes: dag
            .nodes()
            .iter()
            .map(|n| n.call_alias().to_string())
            .collect(),
        deps: dag
            .dependencies()
            .iter()
            .map(|(k, v)| (k.clone(), v.iter().cloned().collect()))
            .collect(),
        order: dag
            .topological_order()
            .map(|n| n.call_alias().to_string())
            .collect(),
        cycles: dag.cycles().to_vec(),
        acyclic: dag.is_acyclic(),
    }
}

/// Builds the DAG of a 1.3 workflow `w` with `body`, after `PRELUDE`.
fn dag(body: &str) -> Dag {
    dag_of_source(&format!(
        "version 1.3\n\n{PRELUDE}workflow w {{\n{body}\n}}\n"
    ))
}

// ─── Edges ───────────────────────────────────────────────────────────────────

#[test]
fn member_access_creates_edge() {
    let d = dag("  call t as a\n  call t as b { x = a.out }");
    assert_eq!(d.deps_of("a"), Vec::<&str>::new());
    assert_eq!(d.deps_of("b"), ["a"]);
    assert_eq!(d.order(), ["a", "b"]);
}

#[test]
fn after_clause_creates_edge_and_reorders() {
    let d = dag("  call t as b after a\n  call t as a");
    assert_eq!(d.deps_of("b"), ["a"]);
    assert_eq!(d.order(), ["a", "b"]);
}

#[test]
fn after_naming_unknown_call_is_ignored() {
    let d = dag("  call t as b after nope");
    assert_eq!(d.deps_of("b"), Vec::<&str>::new());
    assert_eq!(d.order(), ["b"]);
}

#[test]
fn bare_call_reference_creates_edge() {
    let d = dag("  call t as a\n  call t as b { x = length([a]) }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn dependencies_are_direct_only() {
    let d = dag("  call t as a\n  call t as b { x = a.out }\n  call t as c { x = b.out }");
    assert_eq!(d.deps_of("c"), ["b"]);
    assert_eq!(d.order(), ["a", "b", "c"]);
}

// ─── Expression kinds ────────────────────────────────────────────────────────

/// The first four are Java misses: its expression walk has no case for map,
/// pair, object, or struct literals.
#[rstest]
#[case::map_value(r#"{"k": a.out}"#)]
#[case::map_key(r#"{a.out: "v"}"#)]
#[case::pair("(a.out, 0)")]
#[case::object("object { f: a.out }")]
#[case::struct_literal("S { f: a.out }")]
#[case::array("[a.out]")]
#[case::function_argument("select_first([a.out])")]
#[case::string_placeholder(r#""n=~{a.out}""#)]
#[case::index_target("a.outarr[0]")]
#[case::index_value("[1, 2][a.out]")]
#[case::ternary("if a.flag then 1 else 2")]
#[case::binary("a.out + 1")]
#[case::unary("-a.out")]
fn finds_reference_inside(#[case] expression: &str) {
    let d = dag(&format!(
        "  call t as a\n  call t as b {{ x = {expression} }}"
    ));
    assert_eq!(d.deps_of("b"), ["a"], "expression: {expression}");
}

// ─── Through declarations and scatter variables (Java misses) ────────────────

#[test]
fn follows_declaration() {
    let d = dag("  call t as a\n  Int n = a.out\n  call t as b { x = n }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn follows_declaration_chain() {
    let d = dag("  call t as a\n  Int n = a.out\n  Int m = n + 1\n  call t as b { x = m }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn follows_declaration_declared_after_the_call() {
    let d = dag("  call t as b { x = n }\n  Int n = a.out\n  call t as a");
    assert_eq!(d.deps_of("b"), ["a"]);
    assert_eq!(d.order(), ["a", "b"]);
}

#[test]
fn follows_shorthand_call_input() {
    let d = dag("  call t as a\n  Int x = a.out\n  call t as b { x }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn follows_scatter_variable() {
    let d = dag("  call t as a\n  scatter (i in a.outarr) {\n    call t as b { x = i }\n  }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn declaration_in_scatter_depends_on_its_collection() {
    let d = dag(
        "  call t as a\n  scatter (i in a.outarr) {\n    Int y = 1\n  }\n  call t as b { xs = y }",
    );
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn sibling_scatters_scope_their_variables() {
    let d = dag("  call t as a\n  call t as c\n\
         \x20 scatter (i in a.outarr) {\n    call t as b { x = i }\n  }\n\
         \x20 scatter (i in c.outarr) {\n    call t as d { x = i }\n  }");
    assert_eq!(d.deps_of("b"), ["a"]);
    assert_eq!(d.deps_of("d"), ["c"]);
}

#[test]
fn unrelated_declarations_add_no_edges() {
    let d = dag("  call t as a\n  Int n = 5\n  call t as b { x = n }");
    assert_eq!(d.deps_of("b"), Vec::<&str>::new());
}

/// Inside the scatter, `i` is the scatter variable, not the call named `i`.
#[test]
fn scatter_variable_shadows_outer_names() {
    let d = dag(
        "  call t as i\n  call t as a\n  scatter (i in a.outarr) {\n    call t as b { x = i }\n  }",
    );
    assert_eq!(d.deps_of("b"), ["a"]);
}

/// WDL 1.3 allows mutually exclusive branches to declare the same name. A call
/// after the conditional depends on every branch's declaration (plus the
/// branch conditions).
#[test]
fn same_declaration_in_exclusive_branches_unions_deps_outside() {
    let d = dag(
        "  call t as cond\n  call t as a\n  call t as b\n  call t as c\n\
         \x20 if (cond.flag) {\n    Int n = a.out\n  } else if (b.flag) {\n    Int n = b.out\n  } else {\n    Int n = c.out\n  }\n\
         \x20 call t as after_if { x = n }",
    );
    assert_eq!(d.deps_of("after_if"), ["a", "cond", "b", "c"]);
}

/// Inside a branch, a reference to a name declared in multiple branches
/// resolves only to that branch's declaration, not a sibling branch's.
#[test]
fn same_declaration_in_exclusive_branches_scopes_inside_each_branch() {
    let d = dag(
        "  call t as cond\n  call t as a\n  call t as b\n\
         \x20 if (cond.flag) {\n    Int n = a.out\n    call t as c1 { x = n }\n  } else {\n    Int n = b.out\n    call t as c2 { x = n }\n  }",
    );
    assert_eq!(d.deps_of("c1"), ["a", "cond"]);
    assert_eq!(d.deps_of("c2"), ["b", "cond"]);
}

/// A call in an outer `else` branch after a nested `if`/`else` that declares
/// `n` depends on both inner branches' declarations, not on an `n` declared in
/// the mutually exclusive outer `if` branch.
#[test]
fn same_declaration_in_nested_conditional_excludes_mutually_exclusive_outer_branch() {
    let d = dag(
        "  call t as cond1\n  call t as cond2\n  call t as a\n  call t as b\n  call t as c\n\
         \x20 if (cond1.flag) {\n    Int n = a.out\n  } else {\n    if (cond2.flag) {\n      Int n = b.out\n    } else {\n      Int n = c.out\n    }\n    call t as d { x = n }\n  }",
    );
    assert_eq!(d.deps_of("d"), ["b", "cond1", "cond2", "c"]);
}

// ─── Enclosing scatters and conditionals (documented by Java, not implemented) ─

#[test]
fn call_in_scatter_depends_on_collection() {
    let d = dag("  call t as a\n  scatter (i in a.outarr) {\n    call t as b\n  }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn call_in_conditional_depends_on_condition() {
    let d = dag("  call t as a\n  if (a.flag) {\n    call t as b\n  }");
    assert_eq!(d.deps_of("b"), ["a"]);
}

#[test]
fn else_if_and_else_branches_depend_on_every_earlier_condition() {
    let d = dag(
        "  call t as a\n  call t as c\n\
         \x20 if (a.flag) {\n    call t as b1\n  } else if (c.flag) {\n    call t as b2\n  } else {\n    call t as b3\n  }",
    );
    assert_eq!(d.deps_of("b1"), ["a"]);
    assert_eq!(d.deps_of("b2"), ["a", "c"]);
    assert_eq!(d.deps_of("b3"), ["a", "c"]);
}

#[test]
fn nested_blocks_accumulate_dependencies() {
    let d = dag("  call t as a\n  call t as c\n\
         \x20 if (a.flag) {\n    scatter (i in c.outarr) {\n      call t as b\n    }\n  }");
    assert_eq!(d.deps_of("b"), ["a", "c"]);
}

#[test]
fn collects_nested_calls_in_source_order() {
    let d = dag(
        "  call t as a\n\
         \x20 scatter (i in [1]) {\n    call t as b\n    if (true) {\n      call t as c\n    }\n  }\n\
         \x20 if (false) {\n    call t as d\n  } else if (true) {\n    call t as e\n  } else {\n    call t as f\n  }\n\
         \x20 call t as g",
    );
    assert_eq!(d.nodes, ["a", "b", "c", "d", "e", "f", "g"]);
}

// ─── Ordering ────────────────────────────────────────────────────────────────

/// Java returns these in hash order.
#[test]
fn independent_calls_keep_source_order() {
    let names = [
        "align_reads",
        "mark_duplicates",
        "base_recalibration",
        "call_variants",
        "filter_variants",
        "annotate",
        "collect_metrics",
    ];
    let body: String = names.iter().map(|n| format!("  call t as {n}\n")).collect();
    let d = dag(&body);
    assert_eq!(d.order(), names);
}

/// When several calls become ready at once, the earliest in source order runs
/// first: `b` is released by `c` and comes before the already-ready `d`.
#[test]
fn ready_calls_are_taken_in_source_order() {
    let d = dag("  call t as a\n  call t as b after c\n  call t as c\n  call t as d");
    assert_eq!(d.order(), ["a", "c", "b", "d"]);
}

// ─── Duplicate aliases ───────────────────────────────────────────────────────

/// WDL 1.3 allows mutually exclusive branches to call under the same name
/// (spec examples `if_else.wdl`, `optional_with_default.wdl`). Java keys nodes
/// by alias, so its `topologicalOrder()` drops one of these calls. A reference
/// to the shared name depends on both calls: `after_greet` comes first in
/// source, so an edge to only one `greet` would let it run between them.
#[test]
fn same_alias_in_exclusive_branches_keeps_both_calls() {
    let d = dag(
        "  call t as after_greet { x = greet.out }\n  call t as a\n\
         \x20 if (a.flag) {\n    call t as greet { x = 1 }\n  } else {\n    call t as greet { x = 2 }\n  }",
    );
    assert_eq!(d.nodes, ["after_greet", "a", "greet", "greet"]);
    assert_eq!(d.order(), ["a", "greet", "greet", "after_greet"]);
    assert_eq!(d.deps_of("after_greet"), ["greet"]);
}

/// The same holds when the duplicate is an error, so no call is lost.
#[test]
fn duplicate_aliases_are_distinct_nodes() {
    let d = dag("  call t as a\n  call t as a\n  call t as b { x = a.out }");
    assert_eq!(d.nodes, ["a", "a", "b"]);
    assert_eq!(d.order(), ["a", "a", "b"]);
    assert!(d.acyclic);
    assert_eq!(
        d.deps.len(),
        2,
        "one dependency entry per alias: {:?}",
        d.deps
    );
}

// ─── Cycles ──────────────────────────────────────────────────────────────────

#[test]
fn two_call_cycle() {
    let d = dag("  call t as a { x = b.out }\n  call t as b { x = a.out }");
    assert!(!d.acyclic);
    assert_eq!(d.cycles, [["a", "b"]]);
    assert!(d.order.is_empty());
}

#[test]
fn three_call_cycle_lists_each_call_before_its_dependency() {
    let d = dag(
        "  call t as a { x = c.out }\n  call t as b { x = a.out }\n  call t as c { x = b.out }",
    );
    assert_eq!(d.cycles, [["a", "c", "b"]]);
}

#[test]
fn self_cycle() {
    let d = dag("  call t as a after a");
    assert_eq!(d.cycles, [["a"]]);
    assert!(d.order.is_empty());
}

#[test]
fn cycle_through_declaration() {
    let d = dag("  Int n = b.out\n  call t as a { x = n }\n  call t as b { x = a.out }");
    assert_eq!(d.cycles, [["a", "b"]]);
}

/// Invalid WDL with a cycle between declarations must not cache a partial
/// dependency set for the inner declaration on the first traversal.
#[test]
fn mutual_declaration_cycle_gives_full_deps_to_every_member() {
    let d = dag("  call t as a\n  call t as b\n\
         \x20 Int p = q + a.out\n  Int q = p + b.out\n\
         \x20 call t as c1 { x = p }\n  call t as c2 { x = q }");
    assert_eq!(d.deps_of("c1"), ["b", "a"]);
    assert_eq!(d.deps_of("c2"), ["b", "a"]);
}

/// Figure-8 declaration cycle (`p <-> q <-> r`): resolving `p` first must not
/// memoize partial sets for `q` or `r`.
#[test]
fn figure_eight_declaration_cycle_gives_full_deps_to_every_member() {
    let d = dag("  call t as a\n  call t as b\n\
         \x20 Int p = q + a.out\n  Int q = p + r\n  Int r = q + b.out\n\
         \x20 call t as c1 { x = p }\n  call t as c2 { x = r }\n  call t as c3 { x = q }");
    assert_eq!(d.deps_of("c1"), ["b", "a"]);
    assert_eq!(d.deps_of("c2"), ["b", "a"]);
    assert_eq!(d.deps_of("c3"), ["b", "a"]);
}

#[test]
fn self_referential_declaration_terminates() {
    let d = dag("  call t as a\n  Int p = p + a.out\n  call t as c { x = p }");
    assert_eq!(d.deps_of("c"), ["a"]);
}

#[test]
fn calls_downstream_of_a_cycle_are_omitted_but_not_reported() {
    let d = dag(
        "  call t as z\n  call t as a { x = b.out }\n  call t as b { x = a.out }\n  call t as c { x = a.out }",
    );
    assert_eq!(d.order(), ["z"]);
    assert_eq!(d.cycles, [["a", "b"]]);
}

// ─── Aliases ─────────────────────────────────────────────────────────────────

#[test]
fn unaliased_call_uses_task_name() {
    let d = dag("  call t\n  call t as b { x = t.out }");
    assert_eq!(d.nodes, ["t", "b"]);
    assert_eq!(d.deps_of("b"), ["t"]);
}

#[test]
fn unaliased_namespaced_call_uses_last_path_segment() {
    let d = dag_of_source(
        "version 1.3\n\nimport \"lib.wdl\" as lib\n\n\
         workflow w {\n  call lib.align\n  call lib.sort { x = align.out }\n}\n",
    );
    assert_eq!(d.nodes, ["align", "sort"]);
    assert_eq!(d.deps_of("sort"), ["align"]);
}

// ─── Edge cases ──────────────────────────────────────────────────────────────

#[test]
fn workflow_without_calls() {
    let d = dag("  Int n = 1");
    assert!(d.nodes.is_empty());
    assert!(d.order.is_empty());
    assert!(d.acyclic);
}

#[test]
fn empty_workflow() {
    let d = dag("");
    assert!(d.nodes.is_empty());
    assert!(d.acyclic);
}

/// Every workflow in the spec examples builds, and when it is acyclic its
/// topological order contains every call exactly once with each call after
/// all of its dependencies.
#[test]
fn spec_example_workflows_build_consistent_graphs() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("wdl-grammar")
        .join("spec_examples");
    let mut workflows = 0;
    for version in ["v1_1", "v1_2", "v1_3"] {
        for entry in std::fs::read_dir(root.join(version)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "wdl") {
                continue;
            }
            let Ok(doc) = load_from_str(&std::fs::read_to_string(&path).unwrap()) else {
                continue;
            };
            for workflow in doc.workflows() {
                workflows += 1;
                let dag = WdlWorkflowDag::build(workflow);
                if !dag.is_acyclic() {
                    continue;
                }
                let order: Vec<&str> = dag.topological_order().map(|n| n.call_alias()).collect();
                assert_eq!(order.len(), dag.nodes().len(), "{}", path.display());
                for (position, alias) in order.iter().enumerate() {
                    for dep in &dag.dependencies()[*alias] {
                        let dep_position = order.iter().position(|a| a == dep).unwrap();
                        assert!(
                            dep_position < position,
                            "{}: {alias} ordered before its dependency {dep}",
                            path.display()
                        );
                    }
                }
            }
        }
    }
    assert!(workflows > 100, "only {workflows} workflows found");
}

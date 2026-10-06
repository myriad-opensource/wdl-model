# Task G1 — Port the workflow DAG to Rust

> **STATUS: PLAN ONLY — NOT STARTED.** Written 2026-10-02.
>
> **Open questions in §8 must be answered before implementation starts.** Three
> of them are not style choices — they decide whether this port reproduces
> behaviour that measurement shows is broken.

New task, added at user request (2026-10-02). Not in
`rust/.context/updated_plan_20260928.md`; it was surfaced by the module-presence
matrix in `tools/parity/F1_plan.md` §3.9.

---

## 1. Evidence standard

Everything in §3 was **measured, not read**, by running Java's
`WdlWorkflowDag` over purpose-built inputs on 2026-10-02 via two throwaway
probes (since deleted). The recipe is in §9 and reproducing it takes under a
minute.

This matters because the master plan has been wrong about Java **nine** times,
every time by reading code and forming an opinion. For this task specifically,
**reading Java's own Javadoc would have produced a wrong port** — see §3.2.

---

## 2. What the DAG is

A per-workflow execution dependency graph. Nodes are `call` statements; edges
are "must run before." It answers: *in what order can these calls run, and does
the workflow deadlock?*

Edges come from two sources:

1. **Explicit** — `call b after a`.
2. **Data** — a call input expression referencing `a.out`, where `a` is another
   call's effective alias.

The public surface across the three existing implementations is small and
consistent:

| Operation | Java | Go | Python |
|---|---|---|---|
| build | `WdlWorkflowDag.build(wf, doc)` | `BuildWorkflowDag(ctx, doc, name)` | `WdlWorkflowDag.build(wf, doc)` |
| all nodes, source order | `nodes()` | `Nodes()` | `nodes()` |
| edge map | `dependencies()` | `Dependencies()` | `dependencies()` |
| execution order | `topologicalOrder()` | `TopologicalOrder()` | `topological_order()` |
| cycle check | `isAcyclic()` | `IsAcyclic()` | `is_acyclic()` |
| cycle paths | `cycles()` | `Cycles()` | `cycles()` |

Algorithm in all three: collect calls (recursing into `scatter` / `if`), resolve
aliases, build an edge map, Kahn topological sort, then DFS over the unsorted
remainder to extract cycle paths.

### Sizes

| | Go | Java | Python | Rust |
|---|---:|---:|---:|---:|
| LOC | 455 | 424 | 241 | **absent** |

Python is ~57% of Java at identical behaviour, which is the realistic target:
Rust should land near Python, not Java. Most of Java's bulk is the
`instanceof` cascade that Rust replaces with one `match`.

---

## 3. Measured findings

### 3.1 Four expression families silently drop dependencies

Java's `collectExpressionCallDeps` is a hand-written `instanceof` chain
(`WdlWorkflowDag.java:215-303`) covering **9** expression types. Rust's
`WdlExpression` enum has **17** variants. Four of the gaps are load-bearing —
they are containers that can hold a call reference:

| Input expression | Java finds the dep? |
|---|---|
| `x = a.out` | ✅ |
| `arr = [a.out]` | ✅ |
| `x = select_first([a.out])` | ✅ |
| `m = { "k": a.out }` | ❌ **missed** |
| `p = (a.out, 0)` | ❌ **missed** |
| `o = object { f: a.out }` | ❌ **missed** |
| `s = S { f: a.out }` | ❌ **missed** |

All verified by execution. In each ❌ case Java reports `b <- []` — no edge — so
the topological order is wrong and a real workflow could be scheduled with `b`
before `a`.

**Python inherits all four misses** (same chain, `dag/__init__.py:140-184`).
**Go does not**: it walks the raw ANTLR tree generically
(`dag.go:325-341`, recursing over `GetChildCount`), so containers cost it
nothing. This is the `{java, python}` lineage correlation from
`tools/parity/F1_plan.md` §1, reproduced exactly.

> **Rust gets this for free, and cannot regress it.** A `match` over
> `WdlExpression` is exhaustive — the compiler refuses to build if a variant is
> unhandled. The bug class is unrepresentable. **Do not** write a catch-all
> `_ => {}` arm; that reintroduces it silently.

### 3.2 Java's Javadoc documents behaviour that does not exist

`WdlWorkflowDag.java:39-41` states:

> An implicit dependency is added from any call inside a scatter to the
> scatter's collection expression's data deps, and from any call inside a
> conditional to the conditional's data deps.

**This is not implemented.** `build()` reads only `afterDependencies()` and
`inputs()`; nothing ever inspects `WdlScatter.collection` or
`WdlConditional.condition`. Measured:

```wdl
call t as a
scatter (i in a.outarr) { call t as b }   # Java: b <- []   (expected b <- [a])
if (a.outflag)          { call t as b }   # Java: b <- []   (expected b <- [a])
```

Go and Python do not implement it either. So all three agree on the *behaviour*
and one of them documents the *opposite*.

This is the single most important decision in the port (§8 Q1). The documented
behaviour is **correct** — a call inside `scatter (i in a.outarr)` genuinely
cannot run until `a` completes — and the implemented behaviour is a scheduling
bug.

### 3.3 `topologicalOrder()` returns an arbitrary permutation

Java seeds Kahn's queue by iterating a `HashMap` (`WdlWorkflowDag.java:335,355`),
so ready-set order is **hash order, not source order**. Measured on seven
independent calls:

```
source: [align_reads, mark_duplicates, base_recalibration, call_variants,
         filter_variants, annotate, collect_metrics]
topo:   [call_variants, collect_metrics, filter_variants, base_recalibration,
         annotate, mark_duplicates, align_reads]
```

Every ordering is *valid* (no edges constrain them), but it is scrambled for no
reason, and it is not reproducible across key sets — the same probe with
`shard_1..shard_10` happened to come out in source order, which is exactly why
this needs a test rather than a glance.

Cross-implementation, it is worse:

| | Mechanism | Result |
|---|---|---|
| Java | `HashMap` iteration | arbitrary but stable per run |
| **Go** | **`for alias := range inDegree` on a Go map** | **randomized every single run** |
| Python | `dict` insertion order | source order (accidentally correct) |

Go's `TopologicalOrder()` and `Cycles()` return different results on
consecutive runs of the same input. Its cycle seed loop
(`dag.go:414`) is randomized too.

**Rust should be deterministic and source-ordered**, matching Python. That
deliberately diverges from Java and Go; see §8 Q2.

### 3.4 Duplicate aliases silently drop a node

```wdl
call t as a
call t as a      # duplicate — a semantic error, but the DAG is built anyway
call t as b { input: x = a.out }
```

Measured: `nodes()` returns **3** entries, `topologicalOrder()` returns **2**,
and `isAcyclic()` is `true`. The documented contract —

> If the graph has cycles this list will be shorter than `nodes()`

— is therefore false: the list can be shorter with no cycles at all. Any caller
using `topologicalOrder()` to schedule work silently skips a call.

Root cause: nodes are a `List` but every downstream structure is keyed by alias
(`byAlias`, `inDegree`, `dependents`), so the second `a` overwrites the first.
Go and Python share the shape and the bug.

### 3.5 Smaller defects

| Where | Issue |
|---|---|
| `WdlWorkflowDag.build(wf, document)` | `document` is **never used**. Dead parameter in Java and Python alike. |
| `dfsCycle(..., currentPath, ...)` | Dead parameter; written, never read. |
| `collectCallsFromNode(Object node, ...)` | Takes `Object` and `instanceof`-dispatches, defeating the type system. |
| Go `findCallContext` | Re-searches the whole tree per node (O(n²)) and matches the *first* alias, so duplicates bind wrong. Avoided entirely by the model-based approach. |
| Cycle paths | Reported once per back-edge found; the same cycle can appear multiple times under different rotations. No implementation canonicalises. |

### 3.6 Nothing is tested, and nothing calls it

**There are zero DAG tests in any implementation** — verified by searching every
test tree in the repo. There are also **no callers**: the only files in the repo
that mention the DAG are the three implementations themselves.

So this is 1,120 LOC of dead, untested code in three languages, which neatly
explains §3.1–§3.4: nothing would have caught any of it.

**Consequence for the port: there is no behavioural specification to port
against.** G1 must write the tests that should already exist, and those tests —
not the Java source — are the deliverable that makes this feature real.

---

## 4. Design

### 4.1 Placement

New module `rust/src/dag/mod.rs`, registered in `rust/src/lib.rs` (which
currently has no `dag` entry). Mirrors Java's `model/dag/` and Python's
`model/dag/` package placement.

### 4.2 Shape

```rust
pub struct DagNode<'a> {
    pub call_alias: String,
    pub call: &'a WdlCall,
}

pub struct WdlWorkflowDag<'a> {
    nodes: Vec<DagNode<'a>>,
    dependencies: IndexMap<String, IndexSet<String>>,
    topological_order: Vec<usize>,   // indices into `nodes`
    cycles: Vec<Vec<String>>,
}

impl<'a> WdlWorkflowDag<'a> {
    pub fn build(workflow: &'a WdlWorkflow) -> Self;
    pub fn nodes(&self) -> &[DagNode<'a>];
    pub fn dependencies(&self) -> &IndexMap<String, IndexSet<String>>;
    pub fn topological_order(&self) -> impl Iterator<Item = &DagNode<'a>>;
    pub fn is_acyclic(&self) -> bool;
    pub fn cycles(&self) -> &[Vec<String>];
}
```

Four deliberate decisions, each with a reason:

**Borrow, don't clone.** `DagNode<'a>` holds `&'a WdlCall`, matching Java and
Python (which hold references by nature) without `WdlCall: Clone` churn. The
DAG is a *view* over a workflow.

**`IndexMap`/`IndexSet`, not `HashMap`/`HashSet`.** Insertion-ordered, so
`dependencies()` iterates in source order and output is reproducible. This is
what fixes §3.3 rather than inheriting it. `indexmap` is already a dependency
(`document.rs` uses it), so this adds nothing.

**`topological_order` stores indices, not aliases.** Node identity becomes
positional rather than name-based, which is what makes §3.4 fixable — two calls
aliased `a` are distinct nodes. Exposed as an iterator of `&DagNode` so callers
never see the representation.

**Drop the unused `document` parameter** (§3.5). It is dead in Java and Python
and Rust would need an `#[allow]` or a `_document` binding to keep it. Noted as
a Java/Python finding instead.

### 4.3 Dependency collection

One exhaustive `match` over all 17 `WdlExpression` variants, replacing Java's
~90-line `instanceof` cascade. Scalar literals (`BoolLit`, `IntLit`, `FloatLit`,
`NullLit`) recurse into nothing; the other 13 recurse into their children.
Estimated ~40 lines.

Member-access handling follows Java: walk to the root of an `a.b.c` chain, and
if the root is a `Variable` whose name is a known alias, record the edge — then
still recurse into the target in case of nested references.

---

## 5. Test plan

The deliverable, per §3.6. In-memory via `load_from_str`; **no fixtures added to
`wdl_tests/`**, which is the shared cross-language corpus.

New file `rust/tests/workflow_dag_test.rs`:

| Group | Cases | Pins |
|---|---|---|
| Edges | member access, `after`, both, transitive chain | the core contract |
| **Containers** | map, pair, object, struct, array literals; nested in function args and string placeholders | **§3.1 — the four Java misses** |
| Nesting | calls in scatter, conditional, `else if`, `else`, nested scatter-in-conditional | source-order collection |
| **Implicit deps** | scatter collection, conditional condition, `else if` condition | **§3.2 — pending Q1** |
| Ordering | ≥7 independent calls with realistic names; assert exact source order | **§3.3 — would fail on a Java-faithful port** |
| **Duplicates** | two calls aliased `a`; assert `nodes().len() == topological_order().count()` | **§3.4** |
| Cycles | 2-cycle, 3-cycle, self-cycle, cycle plus acyclic tail | cycle extraction |
| Aliasing | no alias (last path segment), dotted `lib.task`, aliased import | `effective_alias` |
| Edge cases | empty workflow, no calls, call with no inputs, `after` naming an unknown call | no panics |

Per the project standard, **every test must be A/B-verified**: mutate the
implementation, confirm the test fails, revert. A test that passes against
unfixed code proves nothing. The container and ordering groups especially — a
Java-faithful implementation must fail them.

---

## 6. What this does *not* do

- **No validator integration.** Cycle detection is not wired into
  `WdlValidator`, and no new `WdlErrorCode` is added. Workflow-cycle diagnostics
  would be a cross-language parity change affecting the §3.3 vocabulary table in
  `F1_plan.md`; it belongs in its own task.
- **No source positions on nodes.** Go's `WorkflowDagNode` carries
  `Line`/`Column`/`EndLine`/`EndColumn`; **Rust's model has no source ranges at
  all** (only `WdlSemanticError`/`WdlSyntaxError` carry positions). Matching Go
  would mean threading spans through the entire model — a much larger task.
  Rust follows the Java/Python node shape.
- **No fixes to Java, Go, or Python.** Findings are filed (§7), consistent with
  the standing constraint and with F1's filing-only decision.

---

## 7. Findings to file

Append to `java/TODO.md` Part 2 (established precedent, already holds B4's
findings), and create the equivalents:

| File | Findings |
|---|---|
| `java/TODO.md` | §3.1 four container misses · §3.2 Javadoc contradicts code · §3.3 `HashMap`-ordered output · §3.4 duplicate-alias node loss · §3.5 dead `document` and `currentPath` params · §3.6 no tests |
| `go/TODO.md` *(new)* | §3.3 **randomized output every run** (most severe) · §3.4 · §3.5 O(n²) `findCallContext` · §3.6 no tests |
| `python/TODO.md` *(new)* | §3.1 · §3.2 · §3.4 · §3.5 dead `document` param · §3.6 no tests |

Creating `go/TODO.md` and `python/TODO.md` needs a one-line confirmation that
the `java/TODO.md` precedent extends to them (§8 Q5).

---

## 8. Questions — answer before implementing

| # | Question | Recommendation |
|---|---|---|
| **Q1** | **Implement the implicit scatter/conditional dependencies (§3.2)?** Java *documents* them, all three implementations *omit* them. | **Yes, implement them.** The documented behaviour is correct and the omission is a genuine scheduling bug: a call inside `scatter (i in a.outarr)` cannot run before `a`. This is the "lone dissenter is right" case B4 established. It is a deliberate 1-vs-3 divergence and must be commented as such in the source, with the three counterparts filed in §7. **Say so if you would rather match the implementations** — it is a one-line change either way, but it must be a decision, not a default. |
| **Q2** | **Deterministic source-ordered output (§3.3)?** Diverges from Java (hash order) and Go (randomized), matches Python. | **Yes.** Nondeterministic output is untestable, and the Rust port's tests are the only tests this feature has in any language. `IndexMap`/`IndexSet` make it free. |
| **Q3** | **Fix the duplicate-alias node loss (§3.4)?** | **Yes** — index-based node identity (§4.2) makes it nearly automatic. Duplicate aliases are already a `DUPLICATE_DEFINITION` semantic error, so this only affects callers who build a DAG from an invalid workflow; but silently dropping a node is worse than any alternative. |
| **Q4** | **Public API or internal?** `lib.rs` would gain `pub mod dag;`. | **Public**, matching all three counterparts. There are no callers anywhere today (§3.6), so a private module would be dead code that trips the lint gate. |
| **Q5** | **May I create `go/TODO.md` and `python/TODO.md`?** The standing rule is rust-only; `java/TODO.md` was an explicit exception. | **Yes** — same precedent, write-ups only, no code touched. Alternative: fold everything into `java/TODO.md` under per-language headings. |
| **Q6** | **Borrowed `DagNode<'a>` or owned?** | **Borrowed.** A DAG is a view over a workflow. If a `'static` DAG is ever needed, that is a follow-up. |

Q1 is the one I would most like confirmed explicitly: it is the difference
between porting a feature and porting a bug.

---

## 9. Reproducing the measurements

```sh
# from repo root; java/target/classes is prebuilt, Maven is not needed
/Users/bvaisvil/.asdf/installs/java/temurin-11.0.27+6/bin/java \
  --class-path java/target/classes:/Users/bvaisvil/.m2/repository/org/antlr/antlr4-runtime/4.13.2/antlr4-runtime-4.13.2.jar \
  DagProbe.java
```

Notes for whoever re-runs this:

- The toolchain is **JDK 11** — no `record`, no pattern-matching `instanceof`.
  The ambient `JAVA_HOME` is JDK 8 and belongs to an unrelated project; never
  change it globally, use the explicit path above.
- Entry points are `WdlV1Loader.load(src)` → `doc.workflows().get(0)` →
  `WdlWorkflowDag.build(wf, doc)`.
- Probe both a *positive control* (`x = a.out`, which must produce an edge) and
  the case under test. Three of the findings above are "no edge appeared," which
  is indistinguishable from a broken probe without the control.

---

## 10. Effort

| Step | Estimate |
|---|---:|
| `dag/mod.rs` — collection, exhaustive expression match, Kahn, cycle DFS | 0.5 d |
| `workflow_dag_test.rs` — ~35 cases across 9 groups | 0.5 d |
| A/B verification of every test (mutate → confirm failure → revert) | 0.25 d |
| Findings write-ups (§7) | 0.25 d |
| **Total** | **1.5 d** |

Smaller than the 424-LOC Java file suggests: the `instanceof` cascade collapses
into one `match`, and `IndexMap` removes the ordering scaffolding. The test
suite is the larger half, and correctly so — it is the only one that will exist
in any language.

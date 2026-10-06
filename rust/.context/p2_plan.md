# P2 — Model Completeness, Lint Rules, and Infrastructure

## Overview

After P0 (baseline behavior parity) and P1 (semantic rule gaps), P2 addresses
model-layer completeness, missing lint rules, resolver ergonomics, and test-suite
polish. These issues rarely produce silent correctness failures on their own but
either block downstream tooling (source ranges, workflow DAG) or leave the Rust
port structurally weaker than Java.

**Success criteria:** the Rust port is model-complete and infrastructure-complete
relative to Java; every Java lint rule is emitted; test suite has per-file
granularity for spec examples; no duplicate fixture copies.

---

## Task 1 — Port `WdlSourceRange` and thread through nodes

**Problem:** every Java node carries a `WdlSourceRange` field. Rust has zero
source location tracking on any model node, blocking any downstream tooling
(LSP, linters, IDE integrations, diagnostic reporters with spec-parity locations).

### 1.1 Add `WdlSourceRange` type
- **Location:** new file `rust/src/base/source_range.rs`
- **Content:**
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
  pub struct WdlSourceRange {
      pub start_line: u32,
      pub start_column: u32,
      pub end_line: u32,
      pub end_column: u32,
  }

  impl WdlSourceRange {
      pub fn new(start_line: u32, start_column: u32, end_line: u32, end_column: u32) -> Self { ... }
      pub fn point(line: u32, column: u32) -> Self { ... }
  }
  ```
- **Export:** re-export from `rust/src/base/mod.rs`.
- **Java reference:** `base/WdlSourceRange.java`.

### 1.2 Add `source_range` field to nodes
- **Nodes to update** (make `pub source_range: Option<WdlSourceRange>`):
  - `WdlCall` (`statements/mod.rs`)
  - `WdlDeclaration` and `WdlBoundDeclaration`
  - `WdlScatter`, `WdlConditional`
  - `WdlImportStandard`, `WdlImportStar`, `WdlImportMembers`
  - `WdlTask`, `WdlWorkflow` (`definitions/mod.rs`)
  - `WdlStruct`, `WdlStructMember`, `WdlEnum`
- **Rationale for `Option<...>`:** allows constructing partial ASTs and keeps
  `Default` derivations simple. Populate from the ANTLR context in the loader.

### 1.3 Populate in loader
- **Location:** `rust/src/loader.rs`
- **Fix:** for every `enter_*` visitor callback, extract the ANTLR context's
  start/stop tokens and construct a `WdlSourceRange`. Store on the built node.
- **Helper:** consider a small utility
  ```rust
  fn source_range_from_ctx(ctx: &impl ParserRuleContext) -> WdlSourceRange { ... }
  ```

### 1.4 Diagnostic integration (optional)
- Extend `WdlSemanticError` with an optional `source_range: Option<WdlSourceRange>`
  field.
- Populate in validator emission points where the current node's `source_range` is
  available.
- Keep `line` / `char_position_in_line` for backward compatibility.

### Acceptance
- `WdlTask` loaded from a source file has `source_range` populated with
  non-default values.
- New test `rust/tests/source_range_test.rs` asserts specific line/column pairs
  for known fixtures.
- Existing tests must not regress.

---

## Task 2 — Port `WdlWorkflowDag`

**Problem:** the entire `dag/` package is missing from Rust. Consumers who want
workflow call ordering or cycle detection have to reimplement it.

### 2.1 Create module
- **Location:** new directory `rust/src/dag/mod.rs`
- **Export:** add `pub mod dag;` to `rust/src/lib.rs`.

### 2.2 Port the API
- **Java reference:** `dag/WdlWorkflowDag.java` — includes `DagNode`,
  `dependencies()`, `topologicalOrder()`, `isAcyclic()`, `cycles()`.
- **Rust API:** mirror the Java shape:
  ```rust
  pub struct WdlWorkflowDag { ... }
  pub struct DagNode { ... }

  impl WdlWorkflowDag {
      pub fn from_workflow(workflow: &WdlWorkflow) -> Self;
      pub fn dependencies(&self, node: &str) -> Vec<&DagNode>;
      pub fn topological_order(&self) -> Result<Vec<&DagNode>, DagCycleError>;
      pub fn is_acyclic(&self) -> bool;
      pub fn cycles(&self) -> Vec<Vec<&DagNode>>;
  }
  ```
- **Algorithms:** Kahn's algorithm for topological sort; DFS with color-marking
  for cycle detection. Match Java's output ordering when reproducible (Java uses
  `LinkedHashMap` insertion order → use `indexmap::IndexMap` in Rust).

### 2.3 Tests
- New `rust/tests/dag_test.rs`:
  - Simple linear workflow → correct topological order.
  - Diamond workflow → correct order.
  - Self-cycle → `is_acyclic() == false`, `cycles()` returns the self-loop.
  - Mutual cycle → same.
- Cross-check outputs against Java's `WdlWorkflowDagTest` if present.

---

## Task 3 — Port `WdlTypeInference` utility

**Problem:** Java's `WdlTypeInference` provides `inferEnumValueType`,
`inferLiteralExpressionType`, and `mergeCoercibleTypes` — small, self-contained
helpers used by processors and validators. Rust folds some of this inline into
the validator but exposes no reusable utility.

### 3.1 Create module
- **Location:** new file `rust/src/types/inference.rs`
- **Export:** `pub mod inference;` from `rust/src/types/mod.rs`.

### 3.2 API
- `pub fn infer_enum_value_type(shape: &EnumShape) -> WdlType`
- `pub fn infer_literal_expression_type(expr: &WdlExpression) -> WdlType`
- `pub fn merge_coercible_types(a: &WdlType, b: &WdlType) -> Option<WdlType>`

### 3.3 Migrate validator internals
- Update `ValidatorRunner::infer_type` (`validators/mod.rs:235`) and
  `merge_types` (`validators/mod.rs:357`) to delegate to these utilities where
  the logic is spec-standard. Keep validator-specific logic (scope lookups,
  contract-aware inference) inline.

### Acceptance
- Public users can call `wdl_model::types::inference::infer_literal_expression_type(&expr)`.
- Existing validator behavior unchanged (tests still pass).

---

## Task 4 — Missing lint rules

### 4.1 `requirements.docker` deprecated key
- **Location:** `validators/mod.rs` → `lint_task` (~L2930–3010)
- **Fix:** when iterating `requirements` entries, for each entry whose key is
  `"docker"`, emit
  `WdlErrorCode::LintDeprecatedFeature`
  with message `"the 'docker' requirements key is deprecated; use 'container' instead"`.
- **Java reference:** `WdlLintingValidator.java` L113–121.

### 4.2 Deprecated function usage
- **Location:** `validators/mod.rs` → `collect_expression_usage` (~L2545–2613)
- **Fix:** when the expression is `FunctionCallOp(op)`, check
  `op.function.deprecated_in()` against `current_doc_version`. If the function
  is deprecated at or before the current version, emit
  `WdlErrorCode::LintDeprecatedFeature`
  with message `format!("function '{}' is deprecated in WDL {}", op.function.to_wdl_str(), version)`.
- **Java reference:** `WdlLintingValidator.java` L369–380.
- **Note:** no current function has `deprecated_in`, so this is framework
  parity only. Still worth wiring so future stdlib changes work.

### 4.3 Tests
- Add fixtures to `wdl_tests/deprecations/`:
  - `requirements_docker_key.wdl` — task using `requirements { docker: "..." }`
  - (Framework only; no fixture needed for deprecated function until one exists.)
- Extend `rust/tests/deprecation_validation_test.rs` with matching cases.

---

## Task 5 — Struct-literal / object-literal / map-literal assignability walk

**Problem:** Java `isAssignableFrom` walks per-element for struct-literal /
object-literal / map-literal targets. Rust only does a partial array-element
walk inside `validate_bound_declaration`.

### 5.1 Refactor assignability walk
- **Location:** `validators/mod.rs` → `is_assignable_from` (~L443–454)
- **Fix:** expand the shape-specific special cases:
  - Expected `TypeRef(name)` where `name` is a struct + actual is `StructLit`
    or `ObjLit`: verify every literal key matches a struct member, and each
    value expression is assignable to the member's type.
  - Expected `Map(K, V)` + actual is `MapLit`: recursively check each key and
    value against `K` and `V`.
  - Expected `Array(T)` + actual is `ArrayLit`: recursively check each
    element against `T`. Currently exists inline in
    `validate_bound_declaration` (L1872–1888) — hoist it here.
  - Expected `Pair(L, R)` + actual is `PairLit`: check left and right.
- **Java reference:** `WdlExpressionValidator.isAssignableFrom` L210–250 and
  `isStructAssignableFromExpression`.

### 5.2 Remove now-duplicate logic
- Delete the array-element walk in `validate_bound_declaration` (L1872–1888)
  now that `is_assignable_from` handles it uniformly.

### 5.3 Tests
- Add fixtures under `wdl_tests/struct_literal_assignability/`:
  - `struct_literal_wrong_member_type_fail.wdl`
  - `struct_literal_extra_member_fail.wdl`
  - `struct_literal_missing_required_member_fail.wdl`
  - `object_literal_ok.wdl`
- Extend existing `type_assignability_matrix_test.rs`.

---

## Task 6 — Model completeness improvements

### 6.1 `WdlBoundDeclaration.expression` should be `Option`
- **Location:** `rust/src/statements/mod.rs`
- **Fix:** change `pub expression: WdlExpression` to
  `pub expression: Option<WdlExpression>`.
- **Impact:** update all constructors, matches, and processor/validator sites.
- **Rationale:** Java allows a bound declaration with no expression set; some
  grammar paths may produce this.

### 6.2 `WdlStruct::member(name)`
- **Location:** `rust/src/definitions/mod.rs`
- **Fix:** add
  ```rust
  pub fn member(&self, name: &str) -> Option<&WdlStructMember>
  ```
  alongside the existing `member_type`.
- **Java reference:** `WdlStruct.java:45`.

### 6.3 `WdlNumberLiteral.negate()`
- **Location:** `rust/src/expressions/mod.rs`
- **Fix:** add `pub fn negate(&self) -> Self` returning the negated value.
- **Java reference:** `WdlNumberLiteral.java:12`.

### 6.4 `WdlFunctionCallOperation` synchronized setters
- Already covered in P1 Task 6; if not done there, do it here.

---

## Task 7 — HTTP resolver ergonomics

### 7.1 Timeout configuration
- **Location:** `rust/src/resolvers/mod.rs` → `HttpResolver`
- **Fix:** add
  ```rust
  impl HttpResolver {
      pub fn with_timeouts(self, connect: Duration, request: Duration) -> Self { ... }
  }
  ```
  and mirror into `ReqwestFetcher`.
- **Java reference:** `WdlImportResolverApacheHttp` constructor takes
  `(TlsPolicy, Timeout connect, Timeout request)`.

### 7.2 Redirect policy
- **Fix:** add
  ```rust
  pub fn with_redirect_policy(self, policy: reqwest::redirect::Policy) -> Self
  ```
  (guarded behind `cfg(feature = "http-resolver")` since it exposes `reqwest`
  types).
- Default should match Java's Apache HC5 behavior (follow, max 50).

### 7.3 Empty-body check
- **Location:** `rust/src/resolvers/mod.rs` → `ReqwestFetcher::fetch` (~L327–348)
- **Fix:** after `resp.text()`, if the body is empty, return
  `WdlImportError::HttpStatus { status: 200, location }` or a new
  `EmptyBody { location }` variant.
- **Java reference:** `WdlImportResolverApacheHttp.java:107–111`.

### 7.4 Tests
- Add `rust/tests/http_resolver_config_test.rs` (behind `http-resolver`
  feature) exercising timeouts, redirects, and empty-body rejection using
  a stub `HttpFetcher` implementation. No real network required.

---

## Task 8 — Test suite polish

### 8.1 Per-file granularity for spec examples
- **Location:** `rust/tests/spec_parse_test.rs`, `spec_validation_test.rs`
- **Fix:** replace the three aggregate tests with one `#[rstest]` case per
  `.wdl` file. Options:
  1. Enumerate fixtures at build time via `build.rs` and generate an include
     file listing every path.
  2. Use `datatest` crate or `libtest_mimic` for dynamic discovery.
- **Rationale:** matches Java's parameterized reporting; failure locality is
  currently one line per version, not per file.

### 8.2 `imported_documents` populated assertion
- **Location:** wherever spec examples are loaded
- **Fix:** after each `load_file`, if the source references imports, assert
  `!doc.imported_documents.is_empty()`.
- **Java reference:** `assertImportMapsPopulated(doc, filename)` in
  `WdlV1XSpecExamplesTest`.

### 8.3 Extend `WdlImportEdgeCasesTest` accept coverage
- **Location:** `rust/tests/import_edge_cases_test.rs`
- **Fix:** diff Java's `importSuccessCases` source list; add each missing
  case as a Rust `#[case]`.

### 8.4 Delete duplicate fixture copies
- **Paths to remove:**
  - `rust/wdl_tests/` (117 files, unused duplicates)
  - `rust/spec_examples/` (1583 items, unused duplicates)
- **Verification:** run tests before and after to confirm no test references
  these paths (they reference the workspace root instead).

### 8.5 Remove empty test subdirectories
- **Paths:**
  - `rust/tests/common/`
  - `rust/tests/expressions/`
  - `rust/tests/processors/`
  - `rust/tests/resolvers/`
  - `rust/tests/v1/`
  - `rust/tests/validators/`
- All empty. Delete.

### 8.6 Overridable `process_unexpected_node`
- **Location:** `rust/src/processors/base.rs`
- **Problem:** current code uses `debug_assert!` which no-ops in release
  builds → silently drops model corruption.
- **Fix:** add trait method
  ```rust
  fn process_unexpected_node(&mut self, ctx: &dyn WdlNode, node: &dyn WdlNode) {
      panic!("unexpected node kind under {:?}: {:?}", ctx, node);
  }
  ```
  Replace `debug_assert!` calls in `base.rs:137–140`, `205–209`, and
  `appending.rs:432, 530` with calls to this method.
- **Java reference:** `WdlProcessorBase.processUnexpectedNode` L258–265.

---

## Task 9 — Documentation updates

Update `rust/.context/rust_plan.md`:
- Remove open questions #2 and #3 (loader ownership, processor mutable state)
  now that the port is complete.
- Note that `WdlSourceRange`, `WdlWorkflowDag`, and `WdlTypeInference` are
  implemented.
- Refresh the module structure diagram to reflect any new files.

Add a `PARITY.md` document at `rust/PARITY.md` summarizing:
- Which Java behaviors Rust matches.
- Any intentional deviations (e.g. permissive grammar for reserved keywords).
- Any remaining known gaps.

---

## Estimated effort

- Task 1 (source range): ~2 days.
- Task 2 (workflow DAG): ~1.5 days.
- Task 3 (type inference utility): ~1 day.
- Task 4 (lint rules): ~0.5 day.
- Task 5 (assignability walk): ~1 day.
- Task 6 (model completeness): ~0.5 day.
- Task 7 (HTTP resolver): ~0.5 day.
- Task 8 (test polish): ~1 day.
- Task 9 (docs): ~0.5 day.

**Total:** ~8–9 days.

---

## Verification

After all P2 tasks:

```bash
cd rust && cargo test
```

Focus tests:
```bash
cargo test --test dag_test
cargo test --test source_range_test
cargo test --test http_resolver_config_test  # requires --features http-resolver
cargo test --test deprecation_validation_test
```

Full Java suite comparison:
```bash
cd java && mvn test
```

Compare diagnostic counts, codes, and severities on the shared fixture set.
Rust should now match Java 1:1 (modulo the intentional
reserved-keyword-permissive divergence documented in `PARITY.md`).

---

## Non-goals for P2

- P3 items: `throw_on_warnings` default alignment, `env` prefix rendering
  reconciliation, import alias rendering polish.
- Performance parity / benchmarks.

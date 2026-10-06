# P1 — High-Priority Semantic Rule Gaps

## Overview

After P0 restores baseline validator parity, P1 fixes the semantic rules that are
either missing or incorrect in the Rust port. These bugs cause both false negatives
(Java rejects, Rust accepts) and, in a few cases, false positives (Rust rejects,
Java accepts).

**Success criteria:** for every rule listed below, Rust and Java produce identical
diagnostics on the same input.

**Files touched:** `rust/src/validators/mod.rs`, `rust/src/processors/expression.rs`,
`rust/src/expressions/mod.rs` (placeholder-option value type).

---

## Task 1 — Type assignability rule gaps

### 1.1 `String` ↔ enum reference
- **Location:** `is_type_assignable` (~L372–441)
- **Fix:** if expected is `TypeRef(name)` where `name` is in `enum_shapes`, allow
  assignment from `String`. Conversely, if actual is `TypeRef(name)` where `name`
  is in `enum_shapes`, allow assignment to `String`.
- **Java reference:** `WdlExpressionValidator.isTypeAssignable` L705–710.

### 1.2 `Object` ← struct / object / `Map[String, _]`
- **Fix:** if expected is `Primitive(Object)`, accept when actual is:
  - a struct `TypeRef` (in `struct_members`)
  - a `Primitive(Object)`
  - a `Map(String, V)` for any `V`
- **Java reference:** L716–722.

### 1.3 `Map[String, V]` ← struct
- **Fix:** if expected is `Map(String, V)` and actual is a struct `TypeRef` whose
  every member type is assignable to `V`, accept.
- **Java reference:** L723–738.

### 1.4 Struct-to-struct with cycle detection
- **Location:** current struct-to-struct comparison (~L419–437)
- **Fix:** thread a `visited: HashSet<(String, String)>` (name pair) through
  recursive struct compatibility checks. Skip pairs already visited to prevent
  infinite recursion on mutually recursive types.
- **Java reference:** `WdlExpressionValidator.areStructReferencesCompatible`
  L838–876 with `visitingPairs`.
- **Suggested API:** introduce a private helper
  `fn is_struct_compatible(&self, a: &str, b: &str, visited: &mut HashSet<(String,String)>) -> bool`
  and have `is_type_assignable` call it with a fresh set.

### 1.5 `merge_types` should widen
- **Location:** `merge_types` (~L357–369)
- **Problem:** currently returns `a` if either direction is assignable. Never
  widens `Int + Float` to `Float`.
- **Fix:** rewrite as:
  1. If `a == b`, return `a`.
  2. If `a` accepts `b` (i.e. `b` is assignable to `a`), return `a`.
  3. If `b` accepts `a`, return `b`.
  4. If `{a,b}` is `{Int, Float}` in any order, return `Float`.
  5. Otherwise return `None`.
- **Java reference:** `mergeTypes` L673–695.

### 1.6 `infer_type` for `ArrayLit` / `MapLit` uses only first element
- **Location:** `infer_type` (~L235–331), specifically the `ArrayLit` (L251–258)
  and `MapLit` (L259–272) arms.
- **Fix:**
  - For `ArrayLit`: iterate all entries, fold via `merge_types`. Empty literal
    returns `Array(Primitive(String))`? No — return `Array(Primitive(Any))` or
    match Java's fallback. Check Java `inferLiteralExpressionType` L294–326 for
    the correct fallback (`Array[String]` is likely wrong).
  - For `MapLit`: fold keys and values separately.
- **Java reference:** `WdlTypeInference.inferLiteralExpressionType` L294–326.

### 1.7 Acceptance
Add regression tests to `rust/tests/type_assignability_matrix_test.rs`:
- `[1, 1.0]` → inferred `Array[Float]`.
- `["a", "b"]` bound to `Object o = {a: "x"}` — struct/object cases.
- Recursive struct pair — no stack overflow, correct result.

---

## Task 2 — Expression validation rule gaps

### 2.1 Ternary branch compatibility
- **Location:** `validate_ternary_op` (~L1425–1439)
- **Problem:** parameters `_true_ty`, `_false_ty` are unused; only condition is
  checked.
- **Fix:** if both branch types are known (non-`Unknown`), require them to be
  assignable in at least one direction (`is_type_assignable(a, b) || is_type_assignable(b, a)`).
  Otherwise emit `TypeMismatch` with message
  `"ternary branches have incompatible types"`.
- **Java reference:** `WdlStaticAnalysisExpressionValidator.validateTernary` L162–180.

### 2.2 Order comparison rules
- **Location:** `is_orderable` (~L504–515), `are_order_comparable` (~L517–522)
- **Problem:** `is_orderable` includes `Boolean`, so `Bool < Bool` is accepted.
  Also `Int < String` accepted.
- **Fix:**
  - Remove `Boolean` from `is_orderable`.
  - Rewrite `are_order_comparable`: accept only `(Numeric, Numeric)` or
    `(String, String)`.
- **Java reference:** `WdlStaticAnalysisExpressionValidator.areOrderComparable`
  L191–199.

### 2.3 `contains_non_string_map_key` recursion
- **Location:** `contains_non_string_map_key` (~L456–467)
- **Problem:** only inspects top-level `MapLit`.
- **Fix:** recurse through `MapLit` values and keys, `ArrayLit`, `PairLit`,
  `ObjLit`, `StructLit`, and (via `scope_values`) `Variable` references.
- **Java reference:** L423–478.
- **Suggested implementation:** convert to a `fn(&self, expr: &WdlExpression) -> bool`
  with a matching `match` arm per variant.

### Acceptance
- Fixture: `if (a == b) then 1 else "x"` produces `TypeMismatch`.
- Fixture: `1 < true` produces `TypeMismatch` (currently silently accepted).
- Fixture: `write_json({1: "a"})` where the map is inside an array/struct
  produces the expected error.

---

## Task 3 — Function signature validators

### 3.1 Baseline arity errors
- **Location:** for each of these checkers in `validators/mod.rs`, currently
  they short-circuit with `if op.arguments.is_empty()` or `len < 2`:
  - `check_select_first` (~L620)
  - `check_as_map` (~L651)
  - `check_zip` (~L673)
  - `check_write_json` (~L694)
  - `check_contains` (~L703)
  - `check_contains_key` (~L744)
  - `check_length` (~L778)
- **Fix:** at baseline mode, emit `InvalidFunctionArguments` when arity is wrong,
  with the same message text Java uses (e.g. `"expects at least 1 argument"`).
- **Java reference:** `WdlFunctionValidator` — every "always runs" checker
  has an arity error at baseline. See `processSelectFirst` L52–77, `processAsMap`
  L79–112, `processZip` L114–141, etc.

### 3.2 `check_zip` type check
- **Location:** `check_zip` (~L673–692)
- **Fix:** at baseline, if either argument's inferred type is known and not
  `Array(_)`, emit `InvalidFunctionArguments`.
- **Java reference:** L114–141.

### 3.3 `check_as_map` type check
- **Location:** `check_as_map` (~L651–671)
- **Fix:** at baseline, if the argument's inferred type is known and not
  `Array(Pair(_, _))`, emit `InvalidFunctionArguments`.
- **Java reference:** L79–112.

### 3.4 `PairArray` signature match
- **Location:** `matches_signature_type` (~L583)
- **Problem:** currently accepts any `Pair(_, _)`.
- **Fix:** require both `left` and `right` of the pair to be `Array(_)`.
- **Java reference:** `WdlStaticAnalysisExpressionValidator` L325–330.

### Acceptance
- Add regression tests to
  `rust/tests/static_function_signature_matrix_test.rs`:
  - `zip(1, 2)` at baseline → `InvalidFunctionArguments`.
  - `as_map(some_int)` at baseline → `InvalidFunctionArguments`.
  - `select_first()` at baseline → arity error.
- Existing baseline tests must continue to pass.

---

## Task 4 — Expression processor visitor hooks

**Problem:** Java `WdlExpressionProcessor` provides `on*` hooks for compound
nodes that fire *in addition to* child recursion. Rust omits these, so a
passive visitor cannot observe compound nodes without owning traversal.

### 4.1 Add `on_*` hooks
- **Location:** `rust/src/processors/expression.rs`
- **Fix:** add these methods to the `WdlExpressionProcessor` trait, each with
  an empty default body:
  - `on_array_literal(&mut self, expr: &WdlArrayLiteral)`
  - `on_map_literal(&mut self, expr: &WdlMapLiteral)`
  - `on_map_entry(&mut self, entry: &WdlMapEntry)`
  - `on_object_literal(&mut self, expr: &WdlObjectLiteral)`
  - `on_object_entry(&mut self, entry: &WdlObjectEntry)`
  - `on_pair_literal(&mut self, expr: &WdlPairLiteral)`
  - `on_string_literal(&mut self, expr: &WdlStringLiteral)`
  - `on_string_placeholder(&mut self, comp: &WdlStringPlaceholder)`
  - `on_string_placeholder_option(&mut self, opt: &WdlStringPlaceholderOption)`
  - `on_struct_literal(&mut self, expr: &WdlStructLiteral)`
  - `on_struct_entry(&mut self, entry: &WdlStructEntry)`
  - `on_binary_operation(&mut self, op: &WdlBinaryOperation)`
  - `on_unary_operation(&mut self, op: &WdlUnaryOperation)`
  - `on_ternary_operation(&mut self, op: &WdlTernaryOperation)`
  - `on_function_call_operation(&mut self, op: &WdlFunctionCallOperation)`
  - `on_index_access_operation(&mut self, op: &WdlIndexAccessOperation)`
  - `on_member_access_operation(&mut self, op: &WdlMemberAccessOperation)`
- **Wire-up:** at the top of each `process_*` method in the default walker,
  call the corresponding `on_*` hook before recursing into children.
- **Java reference:** `WdlExpressionProcessor` L36–137 and
  `WdlExpressionProcessorBase.processXxx` implementations.

### 4.2 Add dispatch helpers
- **Fix:** add trait methods `dispatch_by_component_type(&mut self, expr: &WdlExpression)`
  and `dispatch_string_component_by_type(&mut self, ctx: &WdlNode, comp: &WdlStringComponent)`
  that fire the appropriate `on_*` hook per variant. Do **not** recurse — this
  is a pure dispatcher.
- **Java reference:** `WdlExpressionProcessor.dispatchByComponentType` L50–111
  and `dispatchStringComponentByType` L114–137.

### Acceptance
- Add `rust/tests/expression_processor_hooks_test.rs`: implement a processor
  that pushes each `on_*` call name into a `Vec<&'static str>` and assert the
  expected sequence for a small expression tree matching Java's expected
  dispatch order.

---

## Task 5 — Placeholder-option value type reconciliation

**Problem:** Rust `WdlStringPlaceholderOption` value is `WdlStringLiteral`,
but Java's is `WdlExpression`. This causes:
- Extra `enter_expression` / `exit_expression` events during traversal
  (`processors/expression.rs:279–290`).
- Model can't represent placeholder options whose value is a non-literal
  expression (e.g. `sep=join_paths([",", " "])`).

### 5.1 Widen the type
- **Location:** `rust/src/expressions/mod.rs` — the `WdlStringPlaceholderOption`
  struct.
- **Fix:** change `pub value: WdlStringLiteral` to
  `pub value: WdlExpression`.
- **Loader impact:** `rust/src/loader.rs` — wherever placeholder options are
  constructed, wrap the literal as `WdlExpression::StrLit(...)` if the grammar
  path only produces literals, or produce a full expression otherwise.
- **Processor impact:** `rust/src/processors/expression.rs` — the walker no
  longer needs to wrap the value in `WdlExpression::StrLit(...)`; just call
  `walk_expression(&opt.value)` directly.
- **Render impact:** `rust/src/processors/render.rs` — `string_literal_to_wdl`
  callers that render placeholder options must switch to `expression_to_wdl`.

### 5.2 Test
- Add fixture placing a non-literal expression as a placeholder option value,
  parse and validate it.
- Regression: existing round-trip tests must continue to produce identical
  output.

---

## Task 6 — Missing tests

### 6.1 `function_test.rs`
Mirror `WdlFunctionTest.java` — 6 tests in `rust/tests/function_test.rs`:
- `from_wdl_str_finds_known_function`
- `from_wdl_str_falls_back_to_nonstandard`
- `variadic_arity_uses_unbounded_sentinel`
- `signatures_expose_known_type_hints`
- `version_metadata_is_exposed`
- `nonstandard_entry_is_variadic_and_versionless`

### 6.2 `function_call_test.rs`
Mirror `WdlFunctionCallOperationTest.java` — 3 tests in
`rust/tests/function_call_test.rs`:
- `set_function_name_resolves_known_function`
- `set_function_name_keeps_custom_nonstandard_function_name`
- `set_function_sets_canonical_name_for_standard_function`

**Note:** these tests reveal an API-shape gap. Java's
`WdlFunctionCallOperation.setFunction(WdlFunction)` re-canonicalizes
`functionName`. Rust exposes public fields with no synchronized setter.
Before writing tests, add these methods to `WdlFunctionCallOperation`:

```rust
impl WdlFunctionCallOperation {
    pub fn set_function_name(&mut self, name: &str) {
        self.function_name = name.to_string();
        self.function = WdlFunction::from_wdl_str(name)
            .unwrap_or(WdlFunction::Nonstandard);
    }

    pub fn set_function(&mut self, function: WdlFunction) {
        if function != WdlFunction::Nonstandard {
            self.function_name = function.to_wdl_str().to_string();
        }
        self.function = function;
    }
}
```

Consider making the fields private if this level of invariant enforcement
matters for the public API.

---

## Estimated effort

- Task 1 (type assignability): ~2 days.
- Task 2 (expression validation): ~1 day.
- Task 3 (function signature validators): ~1 day.
- Task 4 (expression processor hooks): ~1 day.
- Task 5 (placeholder-option value type): ~1 day (touches loader + processors).
- Task 6 (missing tests + setter API): ~0.5 day.

**Total:** ~6–7 days.

---

## Verification

After all P1 tasks:

```bash
cd rust && cargo test
```

Focus tests:
```bash
cargo test --test type_assignability_matrix_test
cargo test --test static_function_signature_matrix_test
cargo test --test expression_operator_semantics_test
cargo test --test function_test
cargo test --test function_call_test
cargo test --test expression_processor_hooks_test
cargo test --test spec_validation_test
```

Cross-check by running Java tests with the same fixture files and comparing
emitted diagnostic codes/messages 1:1 for any fixture that both suites cover.

---

## Non-goals for P1

- Do not add `WdlSourceRange` — P2.
- Do not port `WdlWorkflowDag` — P2.
- Do not add missing lint rules (`docker` key, deprecated function usage) — P2.
- Do not change HTTP resolver API — P2.

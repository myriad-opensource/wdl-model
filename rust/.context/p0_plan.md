# P0 — Critical Behavior Parity Fixes

## Overview

Restore behavior parity between the Rust `WdlValidator` (baseline mode) and Java's
`WdlValidator`. These issues cause the Rust baseline validator to silently accept
documents that Java rejects. Fix these before shipping the Rust port to any consumer
that treats baseline validation as a correctness gate.

**Success criteria:** every Java-baseline `WdlSemanticError` diagnostic can be produced
by `WdlValidator::validate()` in Rust for the same input, with the same code and severity.

**Files touched:** primarily `rust/src/validators/mod.rs`.

---

## Task 1 — Move baseline assignability checks out of `ValidatorMode::Static`

**Problem:** the Rust baseline validator skips checks Java runs at baseline. Users of
`WdlValidator::validate()` in Rust do not receive `TYPE_MISMATCH` / `UNKNOWN_REFERENCE`
diagnostics for common mistakes.

### 1.1 Bound-declaration assignability
- **Location:** `rust/src/validators/mod.rs` → `validate_bound_declaration` (~L1849–1913)
- **Current code:** wraps assignability + non-empty-array check in `if self.mode != ValidatorMode::Base { ... }`
- **Fix:** remove the mode guard around:
  - the assignability check that emits `WdlErrorCode::TypeMismatch`
  - the "non-empty array bound to empty literal" check
- **Java reference:** `WdlValidator.validateBoundDeclaration` L917, L926–934 — no mode gating

### 1.2 Call-input assignability
- **Location:** `rust/src/validators/mod.rs` → `process_workflow_call` (~L1915–2020)
- **Fix:** remove `if self.mode != ValidatorMode::Base` around the call-input
  assignability check → keep emitting `WdlErrorCode::TypeMismatch`.
- **Java reference:** `WdlValidator.processWorkflowCall` L841–849

### 1.3 Unknown call-input name
- **Location:** `rust/src/validators/mod.rs` → `process_workflow_call` (~L1953)
- **Fix:** remove mode guard → emit `WdlErrorCode::UnknownReference` at baseline.
- **Java reference:** L829–836

### 1.4 Missing required call input
- **Location:** `rust/src/validators/mod.rs` → `process_workflow_call` (~L1984–1995)
- **Two fixes:**
  1. Remove mode guard.
  2. **Change error code** from `GenericSemanticError` to `UnknownReference`.
- **Java reference:** L854–864 (emits `UNKNOWN_REFERENCE`).

### 1.5 Private declaration used as call input
- **Location:** `rust/src/validators/mod.rs` → `process_workflow_call` (~L1942–1943)
- **Fix:** change error code from `GenericSemanticError` to `UnknownReference`.
  (No mode guard change needed — this one may already run at base.)
- **Java reference:** L820–828 (emits `UNKNOWN_REFERENCE`).

### Acceptance
- `WdlValidator::new().validate(&doc)` for a fixture with a private-declaration call
  input produces one diagnostic with code `UnknownReference`.
- Same for unknown input name, missing required input, and bound/call type mismatches.
- Existing `WdlStaticAnalysisValidator` and `WdlLintingValidator` tests continue to pass
  (they inherit the same runner; making rules apply at Base means Static/Lint also see
  them — no regression, just wider applicability).

---

## Task 2 — Implement enum choice validation

**Problem:** enum shapes are collected during pre-scan (`ValidatorRunner::enum_shapes`)
but never consulted during expression assignability. Assigning a string literal that is
not one of the declared enum choices is silently allowed.

### 2.1 Extend `is_assignable_from` to check enum choices
- **Location:** `rust/src/validators/mod.rs` → `is_assignable_from` (~L443–454)
- **Fix:** when the expected type is a `WdlType::TypeRef(name)` and `name` is in
  `self.enum_shapes`:
  1. Evaluate the expression via `eval_expr` (only handles constants — that's fine).
  2. If the evaluated value is `EvalValue::Str(s)` and `s` is not in
     `enum_shapes[name].choices`, return false so the caller emits `TypeMismatch`.
  3. If evaluation is `Unknown`, fall through to the current logic (accept — parity
     with Java's conservative handling).
- **Java reference:** `WdlExpressionValidator.isAssignableFrom` L216–224.

### 2.2 Cross-import enum compatibility
- **Location:** `rust/src/validators/mod.rs` → `index_local_enum` (~L1576–1604) and
  the import-processing loop in `validate_imports` (~L1606–1790).
- **Fix:** when an imported enum is aliased and used, verify its choice set matches
  any locally-declared enum with the same aliased name (Java `enumChoiceNames`
  compatibility check).
- **Java reference:** grep `enumChoiceNames` in `WdlValidator.java`.

### Acceptance
- Fixture: an enum `Color = ["red", "green", "blue"]` with a declaration
  `Color x = "purple"` produces one `TypeMismatch` diagnostic under `WdlValidator`.
- Assigning `"red"` (a valid choice) produces zero diagnostics.
- Add these as `rust/tests/enum_choice_validation_test.rs` (new file).

---

## Task 3 — Regression test suite

Add a dedicated fixture directory `wdl_tests/baseline_parity/` mirroring the Java
baseline test cases:

- `bound_declaration_type_mismatch.wdl` — expects `TypeMismatch`
- `bound_declaration_empty_nonempty_array.wdl` — expects `TypeMismatch`
- `call_input_type_mismatch.wdl` — expects `TypeMismatch`
- `call_input_unknown_name.wdl` — expects `UnknownReference`
- `call_input_missing_required.wdl` — expects `UnknownReference`
- `call_input_private_declaration.wdl` — expects `UnknownReference`
- `enum_choice_mismatch.wdl` — expects `TypeMismatch`

New Rust test: `rust/tests/validator_baseline_parity_test.rs`

- One `#[rstest]` case per fixture asserting `(code, severity)` matches Java.
- Use `WdlValidator::new()` (baseline mode) explicitly.

Reference Java outputs by running `mvn test -Dtest=WdlValidatorBaselineTest`
against equivalent fixtures and capturing the emitted codes.

---

## Task 4 — Documentation

Update `rust/.context/rust_plan.md`:

- Note that `ValidatorMode::Base` now matches Java's `WdlValidator` behavior.
- Note that enum validation is active in all modes.

Update the summary in `rust_plan.md` "Implementation Phases → Phase 6" section
to reflect the corrected mode boundaries.

---

## Estimated effort

- Task 1: ~1 day. Mechanical — remove guards, change one error code, add tests.
- Task 2: ~1 day. Requires understanding `eval_expr` behavior on constants and
  verifying `enum_shapes` is populated before expression validation runs.
- Task 3: 0.5 day. Fixture authoring.
- Task 4: 0.25 day. Documentation.

**Total:** ~3 days.

---

## Non-goals for P0

- Do not attempt struct/object/map-literal per-member assignability walks here —
  that's P1.
- Do not port `WdlSourceRange` or `WdlWorkflowDag` — that's P2.
- Do not change `throw_on_warnings` defaults — that's P3.

---

## Verification

After all P0 tasks:

```bash
cd rust && cargo test
```

All existing tests must pass. New baseline-parity tests must pass. Run against the
shared fixture suite to confirm no regression:

```bash
cargo test --test spec_validation_test
```

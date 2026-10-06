# Task B2 — `merge_types` is dead; literal inference does not widen

Status: **PLAN — awaiting decisions on Q1–Q5 before any code is written.**

Prereqs: A1, A2, C2, C1, B1 committed (`efc3f64`); B3 complete in working tree.
Baseline: **160 tests passing, 0 failing**; `cargo fmt --check` clean;
`cargo clippy --offline --all-targets -- -D warnings` clean.

---

## 1. Why this plan diverges from the master plan

`updated_plan_20260928.md` §"Task B2" (L375–440) is **wrong in two places** and
**incomplete in one**. Every claim below was re-verified against source before
being written down. The master plan has now been wrong five times (C1 triage,
B1 acceptance, B1 fixture location, B3 test count, B2); treat it as a lead, not
a spec.

### 1.1 The plan cites the wrong Java function

> Java folds every entry through `mergeCoercibleTypes`
> (`WdlTypeInference.inferLiteralExpressionType` L294–326).

Both halves are wrong:

- Those line numbers don't exist in that file. `mergeCoercibleTypes` lives at
  `WdlTypeInference.java:134`, called from L54, L104, L123–124.
- **`WdlTypeInference.inferLiteralExpressionType` is not Java's general
  inference entry point.** It has exactly one validator caller
  (`WdlExpressionValidator.java:277`) and is reached **only for scalar / Object
  / Struct literals** — never for Array, Map, or Pair. See
  `WdlExpressionValidator.java:271–284`: the `instanceof` guard lists
  `WdlIntLiteral | WdlFloatLiteral | WdlBooleanLiteral | WdlStringLiteral |
  WdlObjectLiteral | WdlStructLiteral`. Array/Map/Pair are handled later, in
  `inferType` itself, with *different* code.

**The correct analogue of Rust's `ValidatorRunner::infer_type` is
`WdlExpressionValidator.inferType` (`WdlExpressionValidator.java:262–421`).**
That is the reference for this task. `WdlTypeInference` is a separate,
narrower utility (and is itself a parity gap — `p2_plan.md` Task 3).

The distinction matters because the two disagree on a detail we must copy
exactly: `WdlTypeInference`'s array loop **bails** on a null item, whereas
`WdlExpressionValidator`'s **skips** it. We want the latter.

### 1.2 The plan omits a fourth `mergeTypes` call site

Java calls `mergeTypes` in **four** places, not three:

| Java site | Purpose | Rust counterpart | State |
|---|---|---|---|
| `WdlExpressionValidator.java:301` | array member | `validators/mod.rs:320–327` | first-entry sample |
| `:322` | map key | `:328–333` | first-entry sample |
| `:323` | map value | `:334–340` | first-entry sample |
| **`:417`** | **ternary branches** | **`:372–374`** | **`.or_else()` — never merges** |

The ternary site is a real, unlisted bug:

```rust
// validators/mod.rs:372-374
WdlExpression::TernaryOp(op) => self
    .infer_type(&op.true_value)
    .or_else(|| self.infer_type(&op.false_value)),
```

`.or_else` takes the first non-`None`. So **`if b then 1 else 2.5` infers `Int`
in Rust and `Float` in Java.** It is the same `merge_types` wiring, so it costs
nothing extra to fix here. See **Q2**.

### 1.3 `PairLit` has the same defect and is also unlisted

`validators/mod.rs:342–348` substitutes `String` for un-inferable sides:

```rust
let l = self.infer_type(&p.left).unwrap_or_else(|| prim(PK::String));
```

Java (`:309–316`) returns **`null` for the whole pair** if either side is null.
Same family of bug, same arm of the same `match`. Folded in. See **Q3**.

---

## 2. What Java actually does (verified, quoted)

### `mergeTypes` — `WdlExpressionValidator.java:673–695`

```java
protected WdlType mergeTypes(WdlType currentType, WdlType nextType) {
  if (nextType == null)    return currentType;   // skip unknowns; do NOT fail
  if (currentType == null) return nextType;
  if (isTypeAssignable(currentType, nextType)) return currentType;
  if (isTypeAssignable(nextType, currentType)) return nextType;
  if (isPrimitive(currentType, INT)   && isPrimitive(nextType, FLOAT)) return primitive(FLOAT);
  if (isPrimitive(currentType, FLOAT) && isPrimitive(nextType, INT))   return primitive(FLOAT);
  return null;
}
```

Rust's current `merge_types` (`validators/mod.rs:424–436`) differs in the two
ways `p1_plan.md` Task 1.5 predicted: no `{Int,Float} → Float` widening, and no
"prefer the more general operand" (it always returns `a`).

### The three literal arms — `WdlExpressionValidator.java:294–326`

```java
// ArrayLiteral (294-307)
WdlType memberType = null;
for (WdlExpression item : entries) {
  WdlType itemType = inferType(item);
  if (itemType == null) continue;          // ← SKIP, not bail
  memberType = mergeTypes(memberType, itemType);
  if (memberType == null) break;           // ← incompatible: stop, stay null
}
return new WdlArrayType(memberType, false, false);   // memberType MAY be null

// PairLiteral (309-316)
if (left == null || right == null) return null;      // whole pair fails
return new WdlPairType(left, right, false);

// MapLiteral (318-326)
WdlType keyType = null, valueType = null;
for (WdlMapEntry entry : entries) {
  keyType   = mergeTypes(keyType,   inferType(entry.getKey()));
  valueType = mergeTypes(valueType, inferType(entry.getValue()));
}                                          // ← no null bail at all
return new WdlMapType(keyType, valueType, false);    // either MAY be null
```

Note the three arms are deliberately inconsistent with each other. We copy that
inconsistency; it is load-bearing (see §3).

### `isTypeAssignable` — `WdlExpressionValidator.java:697–703`

```java
protected boolean isTypeAssignable(WdlType expected, WdlType actual) {
  if (expected == null || actual == null) { return true; }   // ← unknown ⇒ assume OK
  if (!expected.isOptional() && actual.isOptional()) { return false; }
  ...
```

The null check is **above** the optionality guard. Order matters for C1
non-regression (§7).

---

## 3. The twice-deferred empty-literal question is ANSWERED

`p1_plan.md` Task 1.6 flagged `Array[String]` as "likely wrong" but did not
decide; `updated_plan_20260928.md` L408–412 deferred it again with an
instruction to go check. Checked:

> **`[]` infers `Array[<null member>]`.** Not `Array[String]`, and not `null`.

Mechanism: the loop body never executes, `memberType` stays `null`, and L306
constructs `new WdlArrayType(null, false, false)` unconditionally.

`Array[Int] a = []` then produces **zero diagnostics** because:

```
isTypeAssignable(Array[Int], Array[null])
  → ARRAY/ARRAY case → isTypeAssignable(Int, null)
  → L698 `actual == null` → true
```

And `Int a = []` **still errors**, because `isTypeAssignable(Int, Array[null])`
reaches neither the L698 guard (neither side is null) nor any matching case, and
falls through to `false`.

That pair of outcomes is the whole reason this needs a real "unknown" value
rather than a cheap `None`. It will be recorded in a code comment, as the master
plan requires.

---

## 4. Rust cannot currently represent "unknown"

- `WdlArrayType.member_type: Box<WdlType>` and
  `WdlMapType.{key_type, value_type}: Box<WdlType>` (`types/mod.rs:66, 84–85`)
  are **not** `Option`.
- `is_type_assignable(&self, expected: &WdlType, actual: &WdlType)` takes
  non-optional references — there is no null to test.
- So the current code substitutes a *concrete, wrong* `String`
  (`unwrap_or_else(|| prim(PK::String))`, `:325 :333 :339 :343 :346`) exactly
  where Java has "unknown ⇒ assume OK".

Rust **does** already implement Java's L698 at the top level
(`is_assignable_from`, `:555–558`):

```rust
match self.infer_type(expr) {
    Some(actual) => self.is_type_assignable(expected, &actual),
    None => true, // can't infer → assume compatible
}
```

The gap is purely *nested* unknowns.

### 4.1 Options, with measured cost

The handoff notes sized option (c) at "118 `WdlType::` occurrences across 5
files". **That count is misleading** — it includes constructions and `if let`s,
which a new variant does not break. What actually breaks is *exhaustive
matches*, and there are only four:

```
rust/src/types/mod.rs:146   component_type()
rust/src/types/mod.rs:157   is_optional()
rust/src/types/mod.rs:168   with_optional()
rust/src/processors/render.rs:255   type_to_wdl()   (matches TypeComponentType)
```

`TypeComponentType` is referenced in exactly two places (`types/mod.rs:147–151`,
`render.rs:256–266`) — verified by `grep -rn "TypeComponentType::"`. Everything
else in the crate uses `if let` or has a `_` fallback arm.

| | Approach | Real cost | Java fidelity |
|---|---|---|---|
| (a) | `member_type: Option<Box<WdlType>>`, same for map | 5 constructor sites, but **45** `member_type` + **49** `key_type`/`value_type` reads; changes public struct shape | Exact |
| (b) | `infer_type` returns `None` for `[]` | Cheapest; top level already maps `None → true` | **Provably diverges**: accepts `Int a = []`, which Java rejects (§3) |
| (c) | **New `WdlType::Unknown` variant**; `is_type_assignable` returns `true` if either side is `Unknown` | **4 exhaustive matches + 1 new `TypeComponentType` variant** | Exact |
| (d) | Keep the `String` sentinel, special-case empties at the assignability site | Hacky; leaks into every caller | Poor |

**Recommendation: (c).** Faithful, idiomatic, cheap, and it leaves the public
struct shapes of `WdlArrayType`/`WdlMapType` untouched. (a) is equally faithful
but touches 94 field reads for no behavioural gain. (b) is cheapest but is a
known, demonstrable divergence. See **Q1**.

---

## 5. The `Unknown` / `None` invariant (critical design detail)

Java has **one** null that means both "no type at all" (Rust `Option::None`) and
"unknown member type" (Rust `WdlType::Unknown`). Option (c) introduces two
representations, and they must not drift apart, or we get silent divergence.

Concrete case. Given `Array[Int] xs = []`, consider `[xs[0], 1]`:

| | behaviour |
|---|---|
| Java | `inferType(xs[0])` → `memberType()` → `null` → **`continue`** → member = `Int` → `Array[Int]` |
| Naive (c) | `infer_type(xs[0])` → `Some(Unknown)` → merged → `Array[Unknown]` |

**Divergent.** Fix by imposing an invariant:

> **`WdlType::Unknown` may appear only in nested position** (array member, map
> key/value, pair side). Any code path that would yield a bare top-level
> `Unknown` must yield `None` instead.

This reunifies the two representations at exactly the boundary where Java has
one. Implementation: a private helper

```rust
/// Collapses a nested-only `Unknown` back to `None` at the top level, so that
/// `Option<WdlType>` means the same thing Java's `null` return does.
fn demote_unknown(t: Option<WdlType>) -> Option<WdlType> {
    match t { Some(WdlType::Unknown) => None, other => other }
}
```

applied at the `IdxOp` arm (`:389–396`, the only producer — it projects a member
type out of a container) and defensively at the `merge_types` return.

This invariant must be stated as a doc comment on the `Unknown` variant, and is
the single most likely place for this task to go subtly wrong.

---

## 6. Rendering `Unknown` — a Rust-only decision

Java never faces this question, because **Java's diagnostic text never renders
an inferred type.** Verified: `WdlValidator.validateBoundDeclaration:918–924`
emits

```
"Declaration 'x' type is incompatible with expression"
```

with no type interpolation. (Had it interpolated, `typeToWdl(Array[null])` would
NPE at `WdlProcessorBase.java:873`.)

Rust's message **does** interpolate (`validators/mod.rs:2126–2135`):

```
"Cannot assign {actual} to type '{expected}'"
```

and `Int a = []` is a reachable case that produces an error with
`actual = Some(Array(Unknown))`. So `type_to_wdl` needs an `Unknown` arm.

Rust already has a convention for this immediately adjacent, at `:2114` and
`:2132`: an un-inferable type renders as the literal string `null`. Rendering
`Unknown` as `null` is internally consistent and yields
`Cannot assign Array[null] to type 'Int'`. The alternative `?` would be actively
misleading, since `?` means *optional* in WDL syntax. See **Q4**.

`type_to_wdl` is also used by the source-regeneration path
(`processors/appending.rs:166, 357, 401`), but `Unknown` is an inference
artifact that the parser can never produce, so round-tripping is unaffected.

Separately worth noting for the future parity audit, **not** for B2: Rust's and
Java's message *text* for this diagnostic already differ. Out of scope.

---

## 7. C1 non-regression constraint

C1's optionality guard is currently **inert** — instrumentation recorded 320
`is_type_assignable` calls, 46 involving an optional type, and **0** with an
optional `actual`. `infer_function_type` → `Find` returning `String?`
(`:413`) is the only literal producer of an optional type in the crate.

Two hard constraints follow:

1. The `Unknown` short-circuit must sit **above** the optionality guard in
   `is_type_assignable`, mirroring Java L698 vs L701.
2. Merging `T` with `T?` must yield `T?`. Java gets this for free:
   `isTypeAssignable(T, T?)` is false (L701), `isTypeAssignable(T?, T)` is true,
   so `mergeTypes` returns `T?`. A faithful port inherits it. The 13 tests in
   `rust/tests/optional_assignability_test.rs` pin this.

`WdlType::Unknown` carries no optional flag — correct, since Java's `null`
carries none either. `is_optional()` → `false`, `with_optional()` → no-op.

---

## 8. Scope: what B2 does *not* do

The master plan's §"Inherited from C1" (L422–440) bundles a **second, unrelated
concern** into B2: auditing `Variable` / `MemberOp` / `IdxOp` / scatter-conditional
rewrapping so that optionality actually propagates through inference.

That is orthogonal to literal widening — different arms, different failure mode,
different tests, and it overlaps the "scatter/conditional output rewrapping"
P1 cluster already recorded at `rust/tests/spec_validation_test.rs:34–41`.
Bundling it would make B2 unreviewable and would blur A/B verification.

**Recommendation: split it out as a new Task B4.** See **Q3**.

Also explicitly out of scope:

- `processors::base::infer_enum_value_type` (`processors/base.rs:271`) diverging
  from `WdlTypeInference.java:47–50` — an open item from B1. It lives in the
  *processor* layer; changing it could move processor output, which B2 has no
  test coverage for.
- `StructLit` inference: Rust returns `TypeRef(name)`; Java routes through
  `inferLiteralExpressionType` with an `Object` fallback
  (`WdlExpressionValidator.java:277–283`). Possible divergence — log for the
  parity audit, do not touch here.

---

## 9. Implementation steps (pending Q1–Q5)

Assuming (c), yes-to-ternary, yes-to-split:

1. **`rust/src/types/mod.rs`**
   - Add `WdlType::Unknown` with the §5 invariant as a doc comment and the §3
     `[]` answer recorded.
   - Add `TypeComponentType::Unknown`.
   - Extend `component_type()`, `is_optional()` (→ `false`), `with_optional()`
     (→ no-op).
2. **`rust/src/processors/render.rs`** — `type_to_wdl` arm per Q4.
3. **`rust/src/validators/mod.rs`**
   - `is_type_assignable`: `Unknown` on either side ⇒ `true`, placed **above**
     the optionality guard (Java L698 > L701).
   - `merge_types`: rewrite to Java L673–695 exactly; drop `#[allow(dead_code)]`
     and the `TODO(B2)` comment.
   - `ArrayLit` arm: fold all entries, `continue` on `None`, `break` when the
     merge fails, return `Array(Unknown)` when the member is still unknown.
   - `MapLit` arm: fold keys and values over all entries, **no** bail.
   - `PairLit` arm: `None` if either side is `None`.
   - `TernaryOp` arm: `merge_types(true_ty, false_ty)`.
   - `IdxOp` arm: apply `demote_unknown` (§5).
4. **`rust/tests/type_assignability_matrix_test.rs`** — regression tests
   (`p1_plan.md` Task 1.7).

Only `rust/` is touched. No `wdl_tests/` fixtures — in-memory tests per the B1
precedent.

## 10. Acceptance

From the master plan, plus the additions this plan establishes:

- [ ] `[1, 2.5]` infers `Array[Float]`.
- [ ] `Array[Int] a = []` produces zero diagnostics.
- [ ] `Int a = []` still produces a `TypeMismatch` (guards against option (b)).
- [ ] `if b then 1 else 2.5` infers `Float`. *(new — §1.2)*
- [ ] `(1, None)` infers `None`, not `Pair[Int, String]`. *(new — §1.3)*
- [ ] `[xs[0], 1]` where `xs = []` infers `Array[Int]`. *(new — §5 invariant)*
- [ ] `merge_types` no longer appears in clippy output; **zero
      `#[allow(dead_code)]` remain in the crate, which closes Task A2.**
- [ ] The §3 empty-literal answer is recorded in a code comment.
- [ ] 160 existing tests still pass.

## 11. Validation

```
cargo build --offline
cargo fmt -- --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline --no-fail-fast          # expect 160 + new
git submodule status                          # clean at 27defc2
```

**A/B verification of every new test is mandatory.** B1 established that
revert-only A/B is insufficient — 3 of its 6 tests needed *targeted mutations*
to prove they bite. Budget for this.

### 11.1 Anticipated fallout

Widening is a **behaviour change that can introduce new errors**, e.g.
`Array[Int] a = [1, 2.5]` currently infers `Array[Int]` (first-entry sample) and
passes; after B2 it infers `Array[Float]` and correctly **fails**. If any
existing test or spec example in `rust/tests/spec_validation_test.rs` relies on
the old lenient behaviour, that is a *true positive* being surfaced, not a
regression — but it must be individually triaged and written up, not
blanket-suppressed. C1 §5.6 applies: `spec_validation_test.rs` is the only suite
in the repo validating *valid* spec examples; do not weaken it.

---

## 12. Questions

**Q1 — How should Rust represent "unknown type"? (§4)**
Recommend **(c), a new `WdlType::Unknown` variant**. Exact Java fidelity, only
4 exhaustive matches to extend, public struct shapes untouched. (a) is equally
faithful but touches 94 field reads; (b) is cheapest but provably accepts
`Int a = []`, which Java rejects; (d) is a hack. Note (c) adds a variant to the
public `WdlType` enum — a breaking change for any downstream exhaustive match,
which is a non-issue in-repo but worth your explicit nod.

**Q2 — Fix the ternary arm in B2? (§1.2)**
Recommend **yes**. It is the fourth `mergeTypes` call site, it is the same
one-line wiring, and leaving it means shipping a known
`Int`-where-Java-says-`Float` bug that nothing else in the backlog owns.

**Q3 — Split the C1-inherited optionality-propagation work into a new Task B4?
(§8)**
Recommend **yes**. Different concern, different tests; bundling makes B2
unreviewable. Also confirm folding the `PairLit` fix (§1.3) **into** B2 — it is
the same `match` arm family and the same `unwrap_or_else(String)` bug.

**Q4 — How should `type_to_wdl` render `Unknown`? (§6)**
Java has no precedent (it never renders inferred types), so this is a Rust-only
call. Recommend **`"null"`**, matching the convention already used 2 lines away
at `validators/mod.rs:2114` and `:2132`, giving
`Cannot assign Array[null] to type 'Int'`. Alternatives: `"?"` (misleading —
`?` means optional in WDL) or `"Unknown"` (no precedent in the codebase).

**Q5 — How should §11.1 fallout be handled if it materialises?**
If widening surfaces a genuine type error in an existing spec example or test,
do you want me to (i) stop and report before changing anything, or (ii) triage
and fix the test in-place, documenting each case in the Outcome section?
Recommend **(ii) with a written-up list**, escalating to you only if a *spec
example itself* turns out to be at fault.

### Decisions (2026-09-30)

| | Decision |
|---|---|
| Q1 | **(c)** — new `WdlType::Unknown` variant |
| Q2 | **Yes** — fix the ternary in B2 |
| Q3 | **Yes** — split optionality propagation into B4; fold `PairLit` into B2 |
| Q4 | **`"null"`** |
| Q5 | Triage as I go; escalate anything major |

---

## 13. Outcome

**Complete.** 168 tests passing (160 baseline + 8 new), 0 failing.
`cargo fmt --check` clean, `cargo clippy --all-targets -- -D warnings` clean,
submodule clean at `27defc2`. Only `rust/` was modified.

### Changes

| File | Δ | What |
|---|---:|---|
| `rust/src/types/mod.rs` | +27 | `WdlType::Unknown` + `TypeComponentType::Unknown`; extended `component_type`, `is_optional` (→ `false`), `with_optional` (→ no-op) |
| `rust/src/processors/render.rs` | +5 | `type_to_wdl` renders `Unknown` as `"null"` |
| `rust/src/validators/mod.rs` | +105/−38 | `merge_types` rewritten + wired; `ArrayLit`/`MapLit`/`PairLit`/`TernaryOp` arms; `Unknown` short-circuit in `is_type_assignable`; `infer_type` choke point |
| `rust/tests/type_assignability_matrix_test.rs` | +153 | 8 in-memory regression tests |

### Deviation from the plan: the invariant needed a choke point, not per-arm patches

§5 proposed applying `demote_unknown` at the `IdxOp` arm, called "the only
producer". **That was wrong.** `process_workflow_scatter`
(`validators/mod.rs:2309`) destructures the collection's inferred type and binds
the member directly into `scope_types`, so `scatter (x in [])` binds `x` to a
bare `Unknown`, which then surfaces through the `Variable` arm — nowhere near
`IdxOp`.

Rather than patch a second arm and hope there is no third, `infer_type` was
split into a public wrapper and an `infer_type_inner`, with the wrapper applying
`demote_unknown` to every result. Since all recursion routes through the
wrapper, the invariant now holds by construction for every present and future
arm. `merge_types` no longer needs its defensive demotes.

(Noted in passing, **not** fixed here: Java's `processWorkflowScatter`
(`WdlValidator.java:876-881`) does not bind the scatter variable's type at all.
Rust binds more than Java does. That is a divergence for the F1 audit, not a B2
regression.)

### A/B verification — two tests initially passed for the wrong reason

Six targeted mutations were applied, each reverted after measuring:

| # | Mutation | Tests that failed |
|---|---|---|
| 1 | `ArrayLit` back to first-entry sample + `String` fallback | `mixed_int_float_array_literal_widens_to_float`, `array_literal_folds_all_entries`, `empty_array_literal_is_assignable_to_any_array` |
| 2 | `[]` → `None` (the rejected option (b)) | `empty_array_literal_is_not_assignable_to_a_non_array` |
| 3 | `TernaryOp` back to `.or_else` | `ternary_branches_merge_rather_than_taking_the_first` |
| 4 | `MapLit` back to first-entry sample | `map_literal_folds_keys_and_values` |
| 5 | `PairLit` back to `unwrap_or(String)` | `pair_with_uninferable_side_is_uninferable` |
| 6 | `demote_unknown` removed from the choke point | `bare_unknown_is_skipped_by_the_array_fold` |

**Three tests had to be rewritten because the first draft did not bite.** The
cause was the same in every case and is worth recording, because it will recur:

> `validate_bound_declaration` contains a **per-element array check**
> (`validators/mod.rs:2168`) that compares each entry of an `ArrayLit` against
> the *declared* member type directly, bypassing inference entirely. Any test
> of the form `Array[T] a = […]` is therefore decided by that check, **not** by
> `infer_type`, and will pass whether or not the literal infers correctly.

`Array[Int] a = [1, 2.5]` and `Array[String] ys = [x, 1]` both failed for that
reason rather than the intended one. The fix is to nest the literal one level
(`Array[Array[Int]] a = [[1, 2.5]]`), which moves it onto the inference path.
The rationale is recorded in the test doc comments so it is not re-broken.

Mutation 2 is the most valuable of the six: it demonstrates on running code that
option (b) would have accepted `Int a = []`, which Java rejects.

### Honest limitation

In `mixed_int_float_array_literal_widens_to_float`, only the *rejecting*
assertion discriminates. The accepting half
(`Array[Array[Float]] a = [[1, 2.5]]`) cannot be made to bite against these
mutations, because `Array[Int]` is assignable to `Array[Float]` via Int→Float
promotion and `Array[Unknown]` is assignable to everything — so it passes under
both correct and incorrect inference. It is retained as a non-regression guard
and labelled as such in the test.

### Fallout: none

§11.1 anticipated that widening might surface new errors in the spec corpus. It
did not — all 160 pre-existing tests passed unchanged on the first run after the
fix. No triage was required and Q5 was never exercised.

That is worth flagging rather than celebrating: it means **the pre-existing
suite had zero coverage of literal type widening**, in any of its four arms.
The 8 new tests are the only thing exercising this code.

### Task A2 now closes

`grep -rn "allow(dead_code)" rust/src/` returns nothing. `merge_types` was the
last one. A2's "complete only after B1–B3 land" checklist is satisfied.

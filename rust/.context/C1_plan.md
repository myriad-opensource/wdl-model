# C1 — `is_type_assignable` never rejects optional → non-optional

Status: **plan written, guard applied in working tree, tests not yet written (pending Q1–Q4)**
Target: `rust/src/validators/mod.rs`
Depends on: C2 (done — C2 touched the same file)
Blocks: nothing

---

## 0. Headline: the master plan's premise is wrong

`updated_plan_20260928.md` §C1 predicted **cascading spec-suite failures**, budgeted
**0.5d fix + 1d triage**, and scheduled C1 early because of that triage risk.

**That premise is false, and it was measured, not guessed.**

With the fix applied, the full suite is **141/141 passing — zero fallout.**

Instrumented run (`eprintln!` probe inside `is_type_assignable`, `-- --nocapture`):

| Metric | Count |
|---|---|
| Total calls to `is_type_assignable` across the whole suite | 320 |
| Calls where *either* side is optional | 46 |
| Distinct optional pairs seen | `expected=String? actual=String` ×25, `expected=Int? actual=Int` ×21 |
| Calls where **`actual` is optional** (i.e. where the new guard could fire) | **0** |

The guard never fires on the current corpus. C1 is **narrow and low-risk**, not
triage-heavy. It should be re-costed at ~0.25d and its scheduling priority is driven by
*correctness*, not by risk of breakage.

The reason the guard is inert is itself a finding — see §5.4.

---

## 1. The bug

`ValidatorRunner::is_type_assignable` (`src/validators/mod.rs:403`) has **no arm that
rejects an optional `actual` being assigned to a non-optional `expected`**. Java enforces
this at `WdlExpressionValidator.java:701–703`, and it is the *only* place Java enforces
optionality in the entire function.

Rust nonetheless gets the *common* cases right — **by accident**:

- `Int ← Int?`: the `expected == actual` early return fails (optionality differs); no
  `match` arm matches `Primitive`/`Primitive` of *identical* kind; so it falls through to
  `_ => false`. Correct, but for the wrong reason.
- `Array[Int] ← Array[Int?]`: the `Array` arm recurses into `Int` vs `Int?`, which hits the
  same accident. Correct.

The accident **fails** wherever an arm matches while *ignoring* optionality. Those arms are:

| Arm | Location | Hole |
|---|---|---|
| Int → Float promotion | `mod.rs:420–424` | `Float ← Int?` wrongly accepted |
| `File`/`Directory` ← `String` | `mod.rs:428–433` | `File ← String?` wrongly accepted |
| `String` ← `File`/`Directory` | `mod.rs:438–443` | `String ← File?` wrongly accepted |
| `Array[T] ← Array[U]` | `mod.rs:453–455` | outer optional ignored: `Array[Int] ← Array[Int]?` wrongly accepted |
| `Map[K,V] ← Map[K2,V2]` | `mod.rs:458–461` | outer optional ignored: `Map[String,Int] ← Map[String,Int]?` |
| `Pair[L,R] ← Pair[L2,R2]` | `mod.rs:464–467` | outer optional ignored: `Pair[Int,Int] ← Pair[Int,Int]?` |
| `TypeRef` name equality | `mod.rs:469+` | `P ← P?` wrongly accepted |

The compound arms (`Array`/`Map`/`Pair`) destructure the outer constructor and recurse into
the *inner* types. Outer optionality is simply never consulted.

---

## 2. Why no test catches it

Two independent reasons, both measured:

1. **The corpus never produces an optional `actual`.** Of 320 calls, 46 involve an optional
   type and **all 46** have the optional on the `expected` side (`Int? ← Int`,
   `String? ← String`). Not one call has an optional `actual`.

2. **`infer_type` almost never propagates optionality.** The only literal producer of an
   optional type in inference is `infer_function_type` → `Find` returning `String?`
   (`mod.rs:377`). `Variable` (via `scope_types`), `MemberOp` (struct / call-output types),
   and `IdxOp` can all in principle yield optional types, but the existing corpus never
   drives them there. So the holed arms are reachable in principle but unreached in practice.

`tests/spec_parse_test.rs` gives no signal here either — it only asserts
`let _ = load_from_path(path)` does not panic across ~493 files (that is task **D1**).

---

## 3. Spec evidence

WDL 1.3 treats `T?` as a distinct type from `T`. An optional value may be `None`, so
assigning `T?` into a `T`-typed declaration is unsound without an explicit unwrap
(`select_first`, `select_all`, or the `if defined(x) then ... else ...` idiom). The
coercion table (`SPEC.md` ~L1950) lists `T → T?` as a widening coercion and does **not**
list the reverse.

Note the coercion table lists `File ← String` and `Directory ← String`. A `String ← File`
row was **not** found — relevant to §5.1.

---

## 4. What Java does

`WdlExpressionValidator.java:697–774`:

```java
protected boolean isTypeAssignable(WdlType expected, WdlType actual) {
  if (expected == null || actual == null) return true;
  if (!expected.isOptional() && actual.isOptional()) return false;   // L701-703
  // String <-> Enum, File/Directory <- String,
  // Object <- Struct/Object/Map[String,_], Map[String,V] <- Struct,
  // Struct <- Struct,
  // then: if componentType differs -> (dead Float<-Int block) -> false
  // then: switch on componentType: PRIMITIVE / ARRAY / MAP / PAIR / TYPEREF
}
```

Java's `componentType` switch **ignores optionality entirely**, exactly like Rust's `match`.
The difference is that Java front-loads the guard at L701, so the switch never has to care.
This is strong evidence the guard is intended as a single global precondition, not as a
per-arm concern.

**Placement equivalence.** Java places the guard first (after the null check); Rust's
committed code has an `expected == actual` early return before it. These are equivalent: if
`expected == actual` then their optionality matches, so the guard could not have fired
anyway. Inserting the guard *after* the early return is therefore behaviour-identical to
Java, and preserves Rust's existing fast path.

---

## 5. Divergence inventory (adjacent findings — NOT part of C1's fix)

These were found while reading Java's `isTypeAssignable` side by side with Rust's. None is
fixed by the C1 guard. Each needs a disposition (see §7).

### 5.1 Rust has a `String ← File/Directory` arm no other implementation has — but it is REQUIRED

`mod.rs:438–447` accepts `String s = someFileValue`. Investigated in depth; the conclusion
reversed my initial read. **The arm must stay.**

**Spec table says no.** `String ← File` / `String ← Directory` appear in the "all globally
valid coercions" table in *none* of 1.1 (L1353), 1.2 (L1776–1777), or 1.3 (L1950–1951).
Only `File ← String`, `Directory ← String`, and (1.3 only) `String ← Enum` are listed.

**Every other implementation lacks the arm:**

| Impl | `String ← File`? | Location |
|---|---|---|
| Java | absent | `WdlExpressionValidator.java:711–714` has only the reverse |
| Python | absent | `wdl_semantic_validator.py:1177–1183` |
| TypeScript | absent | `wdl-semantic-validator.ts:1237–1246` |
| Go | absent | `expression_static.go:820–822` |
| **Rust** | **present** | `mod.rs:438–447` |

**But the spec contradicts its own table.** `wdl-grammar/spec_examples/v1_3/placeholder_coercion.wdl`
— reproduced normatively at `SPEC.md:3194–3214`, expected to *succeed* (its example output
shows all seven booleans `true`), and **not** a `_fail.wdl` file — contains:

```wdl
input { File x }
String x_as_str = x        # direct assignment, NOT interpolation
```

This requires exactly the `String ← File` coercion the table omits.

**Measured:** deleting the arm from Rust breaks **4 tests** —
`spec_v1_1`, `spec_v1_2`, `spec_v1_3` (all three fail on `placeholder_coercion.wdl` with
`Cannot assign File to type 'String'`) and `test_static_function_signature_bad`.

**Why no other implementation notices.** Their spec-example suites only run the validator on
`_fail.wdl` files; valid examples are merely *parsed*. In
`WdlV13SpecExamplesTest.java`, `testParseSpecExample` (L60–80) never constructs a
`WdlValidator`; only the `v13FailExamples` test at L92–97 validates. Python, TypeScript and
Go follow the same shape. **Rust's `spec_validation_test.rs` is the only suite in the repo
that validates the valid spec examples** — which is precisely why Rust is the only
implementation that discovered this. The arm was added deliberately during P1; the reason is
still documented at `rust/tests/spec_validation_test.rs:51–53`.

**Conclusion:** this is not Rust wrongly diverging. Java/Python/TS/Go each have a *latent*
bug that their own test design prevents them from seeing. Rust is correct and better-tested.
The arm's old code comment ("e.g. a `File` returned by `write_map`") was speculative and has
been replaced with the real justification.

### 5.2 Java's Int → Float promotion is unreachable dead code — Java rejects `Float x = 1`

This is the more surprising find. Java's promotion block is:

```java
if (expected.componentType() != actual.componentType()) {
  if (isPrimitive(expected, FLOAT) && isPrimitive(actual, INT)) return true;
  return false;
}
```

But `WdlPrimitiveType.componentType()` **unconditionally returns `ComponentType.PRIMITIVE`**
(`WdlPrimitiveType.java:45–47`), and `isPrimitive` requires `instanceof WdlPrimitiveType`
(`WdlExpressionValidator.java:896–899`). So the guarded block requires the componentTypes to
differ while both operands are primitives — a contradiction. **The block can never execute.**

Control therefore reaches `case PRIMITIVE: return FLOAT == INT` → **`false`**.

I also checked the only public entry point, `isAssignableFrom` (L200–255), for a
literal-level special case that might rescue `Float x = 1`. There is none: it special-cases
null/None, struct/object/map literals, enums, array literals, map literals, and pair
literals, then falls through to `isTypeAssignable(expected, inferType(expr))`.

**Conclusion: Java rejects `Float x = 1` and `Float y = someInt`. Rust accepts both**
(`mod.rs:420–424`). Proven by code reading; I did not execute it, because doing so would
require adding a Java test, which is out of bounds. No existing Java test covers it.

**Cross-implementation check makes this decisive.** The same dead-code structure was
inherited by Python (`wdl_semantic_validator.py:1171–1174`) and TypeScript
(`wdl-semantic-validator.ts:1231–1236`) — both also return `PRIMITIVE` unconditionally from
`componentType()` (`wdl_primitive_type.py:37–39`). In those two the bug is *worse*: their
`File ← String` and `Directory ← String` arms sit in the same dead branch, so Python and
TypeScript also reject the spec's canonical `File path2 = path1` example.

**Go got it right.** `expression_static.go:817–822` places both `Float ← Int` and
`File/Directory ← String` *before* the `expected.kind != actual.kind` check, so both are
reachable. Go's structure matches Rust's.

| Impl | `Float ← Int` reachable? | `File ← String` reachable? |
|---|---|---|
| Java | **no** (dead) | yes (hoisted above the branch) |
| Python | **no** (dead) | **no** (dead) |
| TypeScript | **no** (dead) | **no** (dead) |
| Go | yes | yes |
| **Rust** | **yes** | **yes** |

Rust and Go agree, the spec table explicitly lists `Float ← Int` (L1952), and the three
implementations that disagree do so via an identical structural accident. Rust should keep
its working promotion.

### 5.3 Java has `String ↔ Enum` arms; Rust handles enums elsewhere

Java L706–710 has both `String ← Enum` and `Enum ← String`. Rust routes enum assignability
through `is_assignable_from` / `EnumShape` (reworked in C2) rather than through
`is_type_assignable`. Believed equivalent in effect; flagged only so it is not mistaken for
a gap.

### 5.5 Go has no optionality guard at all

For completeness: `expression_static.go:806–849` strips optionality only when *both* sides
are optional, then falls through a `switch` whose `default: return true` covers all
primitives. So Go accepts `Int x = someOptionalInt` — the exact bug C1 fixes in Rust.
Java, Python and TypeScript all have the guard. Noted only to record that Rust-with-C1
lands on the majority-correct side.

### 5.6 Rust's spec-validation suite is stronger than every other implementation's

Discovered while investigating §5.1. Java/Python/TypeScript/Go spec-example tests run the
validator **only** on `_fail.wdl` files; valid examples are parsed and discarded.
`rust/tests/spec_validation_test.rs` validates the valid examples too. This is why Rust
found the `placeholder_coercion.wdl` issue and the others did not. Worth protecting — and
relevant to **D1**, which proposes strengthening `spec_parse_test.rs` (the *other*, weaker
Rust spec test that only asserts "does not panic").

### 5.4 The upstream gap: `infer_type` does not propagate optionality

The reason the C1 guard is inert (§0) is that inference rarely produces an optional type.
This is a real and larger parity gap than C1 itself, and it is what makes the holes in §1
latent rather than active. It plausibly belongs with **B2** (`merge_types`, currently
orphaned at `mod.rs:388` — no type widening happens anywhere).

---

## 6. Proposed fix

Three lines, inserted after the `expected == actual` early return and before the `match`:

```rust
if !expected.is_optional() && actual.is_optional() {
    return false;
}
```

This is a direct adoption of Java's decision (L701–703), rendered in idiomatic Rust as an
early return rather than restructured into the `match` — matching the "stay close to Java,
stay idiomatic in Rust" policy. Putting it in the `match` would require an arm before every
existing arm and would be strictly worse to read.

**Already applied in the working tree.** `git diff` on `rust/src/validators/mod.rs` shows
exactly this hunk and nothing else.

### A/B measurement — 13 cases, guard off vs. guard on

Measured with a throwaway `tests/c1_probe_test.rs` (since deleted), printing
`v.errors().len()` for each snippet. **7 of 13 cases flip**, all in the correct direction;
6 were already correct and are unchanged.

| # | Case | Guard OFF | Guard ON | |
|---|---|---|---|---|
| 01 | `Int ← Int?` | 1 err | 1 err | already correct |
| 02 | `Int? ← Int?` | 0 | 0 | already correct |
| 03 | `Int? ← Int` | 0 | 0 | already correct |
| 04 | `Array[Int] ← Array[Int?]` (inner) | 1 err | 1 err | already correct |
| 05 | `String ← find(...)` i.e. `String ← String?` | 1 err | 1 err | already correct |
| 06 | `Float ← Int?` | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |
| 07 | `P ← P?` (TypeRef) | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |
| 08 | optional var → required call input | 1 err | 1 err | already correct |
| 09 | `Array[Int] ← Array[Int]?` (outer) | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |
| 10 | `Map[String,Int] ← Map[String,Int]?` | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |
| 11 | `Pair[Int,Int] ← Pair[Int,Int]?` | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |
| 12 | `File ← String?` | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |
| 13 | `String ← File?` | **0 — WRONGLY ACCEPTED** | **1 err** | **FIXED** |

Error messages under the guard are well-formed and specific, e.g.
`Cannot assign Map[String, Int]? to type 'Map[String, Int]'`,
`Cannot assign P? to type 'P'`. No generic/wrong-path diagnostics.

Cases 09–13 were **not** in the original analysis; they were predicted analytically from the
"arms that ignore optionality" reading in §1 and then confirmed empirically. The original
estimate of "2 cases flip" was an undercount by 3.5×.

### Planned test file

`rust/tests/optional_assignability_test.rs`, built from the 13 probe cases. Pending Q3/Q4.

---

## 7. Questions

### Q1 — §5.1: the `String ← File/Directory` arm. **RESOLVED by investigation: keep it.**

My initial lean ("remove / file separately") was wrong. Evidence in §5.1: the arm is
required by the normative spec example `placeholder_coercion.wdl`; removing it breaks 4
Rust tests; and the four other implementations only *appear* to disagree because their spec
suites never validate valid examples. **Recommendation: keep the arm, keep the corrected
comment, take no further action in C1.** Confirm and I'll proceed.

Optional follow-up worth filing separately: the spec's own coercion table is internally
inconsistent with `placeholder_coercion.wdl`. That is an upstream (`wdl-grammar` / OpenWDL)
question, not a Rust one.

### Q2 — §5.2: Java/Python/TS reject `Float x = 1` via dead code. Do we follow?

Strengthened since first draft. Rust's behaviour matches **Go** and matches the spec table
(`Float ← Int`, L1952). The three implementations that reject it do so through an identical
unreachable-branch accident, not a decision.

**Recommendation: keep Rust's working promotion (option (a)).** C1's guard is orthogonal —
`Float ← Int?` is correctly rejected either way.

### Q3 — Keep the 6 already-passing cases as regression pins?

Cases 01–05 and 08 pass identically with and without the guard, so by the "a test proves
nothing until it fails on unfixed code" rule they do not *bite*. But they pin the
correct-by-accident behaviour described in §1, which is fragile precisely because it is
accidental. I lean **keep them**, clearly commented as pins rather than as C1 coverage.

### Q4 — Should C1 also close the §5.4 inference gap?

The guard is inert today because `infer_type` does not propagate optionality. Closing that
would make C1's fix actually load-bearing, but it is a much larger change touching
`Variable`, `MemberOp`, `IdxOp`, and likely `merge_types`. I lean **defer to B2** and note
the linkage in the master plan. Confirm?

---

## 8. Risks

1. **Low blast radius, measured.** 141/141 pass with the guard. The risk that this breaks
   existing behaviour is empirically near zero.
2. **The flip side of Risk 1:** because the guard is inert on the corpus, the new tests are
   the *only* thing exercising it. If they are weak, the fix is unverified. Mitigation: the
   A/B discipline in §6 — each new test must be confirmed to fail with the guard reverted.
3. **Correct-by-accident fragility.** §1's fall-through-to-`_ => false` behaviour means any
   future `match` arm added above `_` that matches ignoring optionality would silently
   reopen a hole — *unless* the guard is present. The guard converts a fragile accident into
   an invariant. This is the strongest argument for the fix independent of test fallout.
4. **Do not parallelize with B1/B2.** C1 edits `is_type_assignable`; C2 already edited
   `is_assignable_from` / `EnumShape` / `index_local_enum` in the same file. B1 will touch
   `value_type_wdl` / `choice_shapes` / `is_compatible_with` there too.

---

## 9. Outcome

**Done.** Shipped exactly the 3-line guard from §6 plus a comment correction on the
`String ← File/Directory` arm. `git diff --stat`: `rust/src/validators/mod.rs | 7 +++, 3 ---`.

### Test results

| | Before | After |
|---|---|---|
| Suite total | 141 passing | **154 passing, 0 failing** |
| New file | — | `rust/tests/optional_assignability_test.rs` (13 tests) |

`cargo build --offline`, `make lint`, `make format` all clean. Submodule unchanged at
`27defc2`.

### The A/B check passed cleanly — 7 of 13 tests bite

Reverting the guard and re-running produced **exactly** the predicted split, first try:

```
test result: FAILED. 6 passed; 7 failed
```

The 7 failures were precisely the 7 `rejects_*` tests; the 4 `pins_*` and 2 `accepts_*`
tests held. Unlike C2 — where this discipline exposed a test passing for the wrong reason —
nothing was mis-specified here.

### §0 premise confirmed wrong

The master plan budgeted **0.5d fix + 1d triage** for predicted cascading spec-suite
failures. Actual fallout: **zero**. No existing test changed behaviour. `updated_plan_20260928.md`
§C1 should be re-costed to ~0.25d, and its "triage-heavy" framing removed.

### §8 Risk 3 turned out to be the real justification

The fix's value is not the 7 cases it flips today — it is that Rust's pre-existing
correctness on `Int ← Int?` was an *accident* of `_ => false` fall-through, not an
invariant. Any future `match` arm inserted above `_` that matches while ignoring optionality
would have silently reopened a hole. The guard converts that accident into an enforced
precondition, which is exactly the role it plays in Java, Python and TypeScript.

### Q1 reversed on evidence

My initial recommendation (remove or separately file the `String ← File/Directory` arm as a
Java divergence) was **wrong**, and four independent checks overturned it — see §5.1. The
arm is required by the normative spec example `placeholder_coercion.wdl`; removing it breaks
4 tests. The four sibling implementations only *appear* to disagree because their
spec-example suites never validate valid examples. Arm kept; misleading comment replaced.

### Decisions taken

- **Q1** — keep the `String ← File/Directory` arm (evidence-reversed).
- **Q2** — keep Rust's working `Float ← Int` promotion. Rust agrees with Go and with the
  spec table; Java/Python/TypeScript reject it only via an unreachable branch.
- **Q3** — kept the 6 non-biting cases as regression pins, labelled as such in a separate
  commented section so nobody mistakes them for C1 coverage.
- **Q4** — deferred the `infer_type` optionality gap to **B2**; cross-referenced from the
  test module docs.

### Follow-ups filed

1. **B2 gains a dependency note.** The guard is inert on the current corpus because
   `infer_type` almost never yields an optional `actual` (320 calls, 46 optional, 0 with
   optional `actual`). Producers worth auditing: `Variable` via `scope_types`, `MemberOp`
   (struct / call-output types), `IdxOp`. `find()` → `String?` is currently the only literal
   optional producer.
2. **Upstream spec inconsistency** (not a Rust task): the 1.3 coercion table claims to list
   "all globally valid coercions" but omits `String ← File`, which
   `placeholder_coercion.wdl` requires. Worth raising against `wdl-grammar`/OpenWDL.
3. **Cross-implementation bugs observed, not actioned** (out of bounds — Rust-only mandate):
   Java/Python/TypeScript have an unreachable `Float ← Int` arm; Python and TypeScript also
   have unreachable `File ← String` / `Directory ← String` arms; Go has no optionality guard
   at all. All four are masked by spec suites that validate only `_fail.wdl` files.
4. **D1 is more valuable than it looks.** §5.6: Rust's `spec_validation_test.rs` is the only
   suite in the repo that validates valid spec examples, and it is what surfaced §5.1. D1
   should strengthen the *other* Rust spec test (`spec_parse_test.rs`, currently only
   "does not panic") without weakening this one.

# C2 — Enum choice membership compares against `"NAME=value"` strings

**Status:** COMPLETE — 141/141 tests pass (133 baseline + 8 new); all gates green.
**Guiding decision (Q1–Q3):** stay close to the Java implementation, but render it
in idiomatic Rust.
**Scope:** `rust/` only.
**Blocks:** Task B1 (B1's compatibility check operates on the field this task splits).

---

## 1. The bug

`ValidatorRunner` keeps a single per-enum record:

```rust
// src/validators/mod.rs:86-91
struct EnumShape {
    value_type_wdl: String,
    choices: Vec<String>,
}
```

`index_local_enum` fills `choices` in **two different formats** depending on
whether the choice carries a value:

```rust
// src/validators/mod.rs:1614-1625
let choices: Vec<String> = en
    .elements
    .iter()
    .map(|c| {
        if let Some(v) = &c.value {
            format!("{}={}", c.name, expression_to_wdl(v))   // "Red=\"#FF0000\""
        } else {
            c.name.clone()                                    // "Red"
        }
    })
    .collect();
```

`is_assignable_from` then performs a **bare-name** membership test against that
same mixed list:

```rust
// src/validators/mod.rs:483-491
if let WdlType::TypeRef(tr) = expected {
    if let Some(enum_shape) = self.enum_shapes.get(&tr.reference_name) {
        if let EvalValue::Str(s) = self.eval_expr(expr) {
            return enum_shape.choices.iter().any(|c| c == &s);
        }
    }
}
```

For `enum Color[String] { Red = "#FF0000" }`, the assignment `Color c = "Red"`
compares `"Red"` against `["Red=\"#FF0000\""]` and returns `false`.

**Every enum that assigns values rejects its own valid choice names.** Valueless
enums happen to work, because for them the two formats coincide.

One field is being asked to serve two incompatible purposes: identity
(structural comparison across imports) and membership (is this string a legal
choice name). They need different renderings.

---

## 2. Why no test catches it

The path is unreachable from every fixture in the repo.

- **The spec corpus does not exercise it.** Exactly one spec example declares an
  enum — `wdl-grammar/spec_examples/v1_3/test_enum_value.wdl` — and it assigns
  via member access (`Color color = Color.Red`), never a string literal.
- **Member access does not reach the branch.** `eval_expr`
  (`src/validators/mod.rs:190`) has no `MemberAccess` arm; it falls to
  `_ => EvalValue::Unknown`. So `Color.Red` skips the `EvalValue::Str` guard
  entirely and falls through to the type-based check. That is why
  `test_enum_value.wdl` passes today.
- **The only other enum fixture is trivial** — `wdl_tests/processor_imports/types.wdl`
  declares `enum Status { OK }`, which is valueless and therefore unaffected.
- **Neither language has a validator-level enum test.** Rust's four enum tests
  (`tests/processor_test.rs:315-396`) and Java's four
  (`WdlProcessorBaseEnumInferenceTest.java`) all cover *type inference* in the
  processor layer, not the validator's assignability branch.

So the bug is reachable only through the `Enum ← String` coercion, and nothing
in the repo performs one.

---

## 3. The spec is explicit about the correct behaviour

WDL 1.3 `SPEC.md:1965-1966`, in the type-coercion table (first column is the
target type, second the source):

| Target | Source | Rule |
|---|---|---|
| `Enum` | `String` | "`String` value must exactly match one of the enum's **choice names**" |
| `String` | `Enum` | "The enum choice is serialized to its **choice name**" |

The membership test must therefore compare against choice **names**. The current
code compares against a name-plus-value rendering, which the spec never
mentions. This is not a Java-parity judgement call — the fix is what the spec
requires, and Java already implements it correctly.

`SPEC.md:1621` also confirms the member-access form is merely the recommended
style ("the `<name>.<choice>` syntax should be used"), not the only legal one,
so the string form is a real code path and not a hypothetical.

---

## 4. What Java does

Java keeps **three** maps on `WdlValidator`, populated together:

```java
// WdlValidator.java:65-67
private final Map<String, EnumShape> enumShapes   = new HashMap<>();  // identity
private final Map<String, WdlType>   enumValueTypes = new HashMap<>();// value type
private final Map<String, Set<String>> enumChoiceNames = new HashMap<>(); // membership
```

```java
// WdlValidator.java:617-619
enumShapes.put(en.getName(), incoming);
enumValueTypes.put(en.getName(), effectiveEnumValueType(en));
enumChoiceNames.put(en.getName(), enumChoiceNameSet(en));
```

Membership reads only the bare-name set, and **falls through** rather than
rejecting when the set is empty:

```java
// WdlExpressionValidator.java:216-224
if (isEnumTypeReference(expectedType)) {
  Object value = evaluate(expression);
  if (value instanceof String) {
    Set<String> choices = enumChoiceNames.get(structName(expectedType));
    if (choices != null && !choices.isEmpty()) {
      return choices.contains(value);
    }
  }
}
```

Identity uses a rendering that is **uniform**, with sentinels rather than a
shape-shifting format:

```java
// WdlValidator.java:1079-1095
String typeText = en.getValueType() == null ? "<implicit>" : typeToWdl.apply(en.getValueType());
...
String value = c.getValue() == null ? "<none>" : expressionToWdl.apply(c.getValue());
orderedChoices.add(c.getKey() + "=" + value);
```

Note that Java's `choices` is **always** `NAME=value` — a valueless choice
renders `"Red=<none>"`, never bare `"Red"`. Rust's branch that emits a bare name
is the divergence that makes the two purposes collide.

---

## 5. Divergence inventory

Everything I found while comparing the two implementations, and whether I
propose to fix it here:

| # | Topic | Java | Rust today | In C2? |
|---|---|---|---|---|
| 1 | Membership list | `enumChoiceNames`, bare names | `EnumShape.choices`, mixed format | **Yes — the bug** |
| 2 | Valueless choice rendering | `"Red=<none>"` | bare `"Red"` | **Q2** |
| 3 | Absent value-type sentinel | `"<implicit>"` | `""` (`unwrap_or_default`) | **Q2** |
| 4 | Empty choice set | falls through to type check | returns `false` | **Q3** |
| 5 | Blank choice names | skipped (`addIfNonBlank`) | not filtered | **Q3** |
| 6 | "Is this an enum?" test | `enumValueTypes.containsKey` | `enum_shapes.contains_key` | **Q4** |
| 7 | Imported enum local name | `resolveImportedTypeLocalName` honours aliases | `index_local_enum(en)` uses raw `en.name` | No — B1/B3 |
| 8 | Re-index conflict | emits `TYPE_MISMATCH` | silent `return` | No — **B1** |

Items 7 and 8 are the substance of Task B1 and are deliberately excluded. Item 8
is the reason `EnumShape::is_compatible_with` is currently dead code carrying an
`#[allow(dead_code)] // TODO(B1)` marker from Task A2.

---

## 6. Proposed fix

**6.1 Split the field.** Replace `EnumShape.choices` with two fields:

```rust
struct EnumShape {
    value_type_wdl: String,
    choice_names: Vec<String>,   // "Red"              — membership
    choice_shapes: Vec<String>,  // "Red=\"#FF0000\""  — identity (B1)
}
```

**6.2 Populate both** in `index_local_enum` (`src/validators/mod.rs:1609`),
rendering `choice_shapes` uniformly as `NAME=value` for every choice.

**6.3 Point the membership test at `choice_names`**
(`src/validators/mod.rs:486`).

**6.4 Point `is_compatible_with` at `choice_shapes`**
(`src/validators/mod.rs:98`). The method stays `#[allow(dead_code)]` until B1
calls it; C2 only ensures it is comparing the right field when B1 arrives.

Estimated diff: ~25 lines across three sites in one file.

**6.5 Tests.** Create `rust/tests/enum_choice_validation_test.rs`:

| Case | Expectation |
|---|---|
| `enum Color[String] { Red = "#FF0000" }`, `Color c = "Red"` | zero diagnostics ← **fails today** |
| same enum, `Color c = "Purple"` | one `TypeMismatch` |
| same enum, `Color c = "#FF0000"` (the *value*) | one `TypeMismatch` — spec says names only |
| valueless `enum Color { Red, Green }`, `Color c = "Red"` | zero diagnostics (regression guard) |
| valueless enum, `Color c = "Purple"` | one `TypeMismatch` |
| `enum Priority { Low = 1 }`, `Priority p = "Low"` | zero diagnostics (non-`String` value type) |
| `Color c = Color.Red` | zero diagnostics (member-access form still falls through) |

The last case guards the `test_enum_value.wdl` spec example against regression.

---

## 7. Questions

### Q1 — Two fields on `EnumShape`, or two maps like Java?

Java uses two separate top-level maps (`enumShapes`, `enumChoiceNames`). But
that split is an artifact of Java's class decomposition: `WdlExpressionValidator`
is a **separate object** constructed with only the maps it needs
(`WdlValidator.java:758-759` passes `enumValueTypes` and `enumChoiceNames` but
not `enumShapes`). Rust has a single `ValidatorRunner` that owns everything, so
that constraint does not exist here.

- **Option A — two fields on `EnumShape`** (what `updated_plan_20260928.md` §C2
  proposed). One insertion site, one source of truth, impossible to desync. A
  deliberate structural deviation from Java, justified by Rust's single-struct
  design.
- **Option B — mirror Java literally**, adding `enum_choice_names: HashMap<String, Vec<String>>`
  alongside `enum_shapes`. Maximal parity; adds a second map that must be kept
  in sync at every insertion point and cleared in `reset` (`src/validators/mod.rs:1819`).

**Recommendation: Option A.** The standing rule is to follow Java's *decisions*,
and Java's decision here is "separate the two concerns" — which Option A honours.
Java's *mechanism* (two maps) is driven by a class boundary Rust does not have,
and copying it would import a desync hazard for no benefit. Flagging it because
it is a visible deviation, so I want your explicit sign-off.

**DECIDED: Option A.** Java's *decision* (separate the two concerns) is adopted;
Java's *mechanism* (two parallel maps, an artifact of its class split) is not,
because a single struct is the idiomatic Rust expression of the same intent and
cannot desync.

Field types, chosen to match Java's semantics idiomatically:

| Field | Java | Rust | Why |
|---|---|---|---|
| `choice_names` | `LinkedHashSet<String>` | `HashSet<String>` | membership-only (`contains`); Java's insertion order is never read, so the ordering half of `LinkedHashSet` carries no meaning. `HashSet` is already imported and gives O(1) lookup. |
| `choice_shapes` | `List<String>` | `Vec<String>` | order **is** significant — `is_compatible_with` compares sequences. |

### Q2 — Adopt Java's `<none>` / `<implicit>` sentinels?

Java renders a valueless choice as `"Red=<none>"` and an untyped enum's value
type as `"<implicit>"`. Rust emits a bare `"Red"` and `""` respectively.

These are only ever compared for equality, so both schemes are internally
consistent and I found no input where they disagree on the *outcome*. The
question is whether to match Java byte-for-byte anyway.

**Recommendation: yes, adopt both sentinels.** It costs two lines, makes the
`choice_shapes` rendering uniform (which is the whole point of the split), and
means a future cross-language diff of these strings lines up. It also removes an
ambiguity that only looks harmless: with bare-name rendering there is no
in-band way to distinguish "no value" from a value that happens to render as
empty.

**DECIDED: adopt both.** `choice_shapes` renders every choice as `NAME=value`
with `<none>` for a valueless choice; `value_type_wdl` uses `<implicit>` when the
enum has no declared value type.

### Q3 — Adopt Java's empty-set fallthrough and blank-name filter?

Two small behavioural differences, both currently making Rust **stricter** than
Java:

- **Empty choice set.** Java's `if (choices != null && !choices.isEmpty())` means
  an enum with zero choices falls through to the ordinary type check. Rust
  returns `false` unconditionally, so *every* string assignment to a choice-less
  enum is rejected.
- **Blank names.** Java's `addIfNonBlank` drops null/blank choice names before
  they reach the membership set. Rust does not filter.

Both are edge cases that need a malformed or empty enum to reach. Adopting them
is ~3 lines.

**Recommendation: adopt both**, under "whatever decision was made in Java we
should make". But I want confirmation, because adopting the fallthrough makes
Rust *more permissive* in one case, and I would rather not loosen a check
silently.

**DECIDED: adopt both.** Idiomatic renderings: the fallthrough becomes an
`if !names.is_empty()` guard inside the existing `if let` rather than an early
`return`; the blank-name filter becomes `.filter(|c| !c.name.trim().is_empty())`
in the iterator chain, matching Java's `addIfNonBlank`.

### Q4 — Add an `enum_value_types` map, or defer to B1?

Java has a third map, `enumValueTypes: Map<String, WdlType>`, which Rust lacks
entirely. Java uses it for two things:

1. **Deciding enum-ness**: `isEnumTypeReference` is
   `enumValueTypes.containsKey(structName(type))` (`WdlExpressionValidator.java:879`).
   Rust uses `enum_shapes.contains_key`, which is equivalent today because both
   maps are written on the same line.
2. **The cross-import value-type conflict check** (`WdlValidator.java:439-449`),
   which emits "Imported enum 'X' has incompatible value types across imports".
   Rust has no equivalent.

Use (2) is squarely Task B1. Use (1) is already satisfied.

**Recommendation: defer to B1.** Adding the map in C2 would leave it write-only
until B1, which is precisely the dead-code situation Tier B exists to eliminate.
I would note it in the B1 task description instead. Confirm you agree, or say the
word and I will fold it into C2.

**DECIDED: defer to B1.** Recorded in `updated_plan_20260928.md` §B1.

### Q5 — Who creates the test file?

`updated_plan_20260928.md` §C2 Acceptance says the behaviour is "covered by the
new `rust/tests/enum_choice_validation_test.rs` from Task B1" — but B1 runs
*after* C2, which would leave C2's fix unverified in the interim.

**Recommendation: C2 creates the file** with the seven cases in §6.5, and B1
extends it with cross-import compatibility cases. Confirm.

**DECIDED: C2 creates it.** B1 extends it.

---

## 8. Risks

1. **Low blast radius, but it is a real behaviour change.** The fix turns a
   silent `false` into `true` for valid enum-name assignments. Nothing in the
   spec corpus exercises the path (§2), so I expect **zero** spec-suite movement
   — if any spec test changes state, that is a signal worth stopping for, not a
   number to update.
2. **`is_compatible_with` stays dead.** C2 repoints it at `choice_shapes` but
   does not call it, so the `#[allow(dead_code)] // TODO(B1)` marker from A2 must
   remain. The A2 gate stays green either way.
3. **Touches `src/validators/mod.rs`, which C1 also edits** (`is_type_assignable`,
   ~line 374-455). The two edit regions do not overlap — C1 is inside
   `is_type_assignable`, C2 is in `is_assignable_from`, `EnumShape`, and
   `index_local_enum` — but they should not be run in parallel by separate
   agents.
4. **Member-access assignment remains unvalidated.** `Color.Red` evaluates to
   `EvalValue::Unknown`, so a *typo'd* `Color.Purple` is not caught by this path
   either. That is a pre-existing gap in both implementations and explicitly out
   of C2's scope; worth filing separately if you want it.

---

## 9. Outcome

All of §6 landed as planned. **Result: 141/141 tests pass** — the 133 baseline,
unchanged, plus 8 new.

| Gate | Result |
|---|---|
| `cargo build --offline` | pass |
| `make lint` (`clippy --all-targets -D warnings`) | pass |
| `make format` | pass |
| `cargo test --offline --no-fail-fast` | **141 passed, 0 failed** |

Diff: 53 insertions / 13 deletions in `src/validators/mod.rs`, plus the new
`tests/enum_choice_validation_test.rs`. Three edit sites, as scoped.

### The §8 Risk-1 prediction held exactly

**Zero** spec-suite movement. The 133 pre-existing tests were unchanged in both
count and outcome; the delta is entirely the 8 new tests. This confirms the §2
reachability analysis: no fixture in the repo performs an `Enum` ← `String`
coercion, so the corrected code path was genuinely untrodden.

### Verified by reverting: 4 of the 8 tests actually bite

A passing test proves nothing unless it fails on the unfixed code, so the
membership lookup was temporarily pointed back at `choice_shapes` (which, for a
valued enum, reproduces the old mixed-list behaviour exactly) and the suite
re-run:

| Test | Under revert |
|---|---|
| `accepts_valid_choice_name_on_valued_enum` | **FAILED** - `Cannot assign String to type 'Color'` |
| `accepts_valid_choice_name_on_valueless_enum` | **FAILED** |
| `accepts_choice_name_on_non_string_valued_enum` | **FAILED** - `Cannot assign String to type 'Priority'` |
| `rejects_the_internal_shape_rendering` | **FAILED** (after being sharpened - see below) |
| the other 4 | passed (correctly - they assert rejections that hold either way) |

### One test was passing for the wrong reason

The first draft of `rejects_the_internal_shape_rendering` used the **valued**
enum, asserting that `Color c = "Red=\"#FF0000\""` is rejected. It passed under
the revert too - meaning it did not discriminate. Cause: the embedded escaped
quotes defeat constant folding, so `eval_expr` returns `EvalValue::Unknown`, the
enum branch is skipped entirely, and the test passes via the ordinary
`String`-vs-`TypeRef` type error rather than via choice-name membership.

Rewritten to use the **valueless** enum, whose shape rendering is `"Red=<none>"`
- no escapes, so it constant-folds cleanly to an `EvalValue::Str` and actually
exercises the membership path. It now fails under the revert as intended.

This is only testable *because* of the Q2 decision to adopt Java's `<none>`
sentinel: under the old bare-name rendering there was no distinct shape string
for a valueless choice to assert against.

### Rust-idiomatic renderings of the Java decisions

| Java | Rust |
|---|---|
| `Set<String>` (`LinkedHashSet`) for names | `HashSet<String>` - membership-only, ordering never read |
| `List<String>` for shapes | `Vec<String>` - order is compared, so it matters |
| `choices != null && !choices.isEmpty()` | `if !enum_shape.choice_names.is_empty()` nested inside the existing `if let`, so the fallthrough is structural rather than an early return |
| `addIfNonBlank` | `.filter(\|c\| !c.name.trim().is_empty())` in the iterator chain |
| `c.getValue() == null ? "<none>" : ...` | `.map(expression_to_wdl).unwrap_or_else(\|\| "<none>".to_string())` |

### Follow-ups

1. **`choice_shapes` is write-only until B1.** It carries
   `#[allow(dead_code)] // TODO(B1)` alongside `value_type_wdl` and
   `is_compatible_with`. B1's acceptance criteria were updated to require
   removing all three markers.
2. **Q4 recorded in B1.** `updated_plan_20260928.md` §B1 gained an "Inherited
   from C2" subsection covering the missing `enumValueTypes` map and the
   second, distinct "incompatible value types across imports" diagnostic that
   Rust does not emit.
3. **Member-access choices are still unvalidated** (§8 Risk 4). `Color.Purple`
   evaluates to `EvalValue::Unknown` and is silently accepted;
   `accepts_member_access_choice_reference` pins the current fall-through
   behaviour so a future fix is a deliberate change rather than an accident.
   Pre-existing in **both** implementations - Java's `evaluate()` does not fold
   member access either - so fixing it would be a parity *improvement*, not a
   parity *fix*. Not filed; raise if wanted.

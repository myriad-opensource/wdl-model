# B1 — Cross-import enum compatibility is collected and discarded

Status: **decisions taken (Q1–Q5 all → full Java parity), implementing**
Target: `rust/src/validators/mod.rs`, `rust/tests/enum_choice_validation_test.rs`,
new fixtures under `wdl_tests/enum_validation/`
Depends on: C2 (done — `choice_shapes` / `value_type_wdl` now render in Java's format)

---

## 0. Headline

The master plan frames B1 as "wire up the dead `is_compatible_with`". Investigation found
the scope is **wider than one check and narrower than the acceptance criteria**:

- **Wider:** Rust indexes imported types under their **original name, ignoring aliases**,
  and `import { X } from "..."` (members-form) does not index structs or enums **at all**.
  So the remedy every Java diagnostic recommends — *"use aliases to disambiguate"* — does
  not currently work in Rust. Emitting that advice without fixing aliasing would tell users
  to do something that doesn't help.
- **Narrower:** Java's third enum diagnostic ("incompatible value types across imports")
  is, as far as I can determine, **unreachable** — the same class of dead code found in
  C1 §5.2. Master-plan Acceptance bullet 3 asks for a test proving it fires; I do not
  believe such a test can be written.

Both need a decision before I write code.

---

## 1. The bug

```rust
// validators/mod.rs:1635-1638
fn index_local_enum(&mut self, en: &WdlEnum) {
    if self.enum_shapes.contains_key(&en.name) {
        return; // already indexed
    }
```

Every duplicate enum name is silently dropped. `EnumShape::is_compatible_with`
(`mod.rs:113`), `value_type_wdl` (`mod.rs:98`) and `choice_shapes` (`mod.rs:106`) are all
`#[allow(dead_code)]` with `TODO(B1)` markers. The shape data is computed correctly by C2
and then discarded.

Two incompatible `Color` enums arriving from two imports produce **zero** diagnostics.

Contrast `index_local_struct` (`mod.rs:1600-1633`), which *does* perform the equivalent
check — but inline, against a rebuilt `IndexMap`, not via `StructShape::is_compatible_with`
(which is therefore also dead).

---

## 2. Why no test catches it

- `wdl_tests/import_validation/` has a `struct_conflict` fixture but **no enum equivalent**.
- `rust/tests/import_validation_test.rs:31` asserts only `validate(&doc).is_err()` for
  `struct_conflict` — no code or message assertion. Nothing in the Rust suite pins any
  import-conflict diagnostic's identity.
- `wdl_tests/enum_validation/` does not exist.
- C2's `rust/tests/enum_choice_validation_test.rs` covers membership only, single-document.

---

## 3. Spec evidence

WDL 1.3 requires imported types to be unambiguous; `SPEC.md` "Import Aliasing" specifies
`alias X as Y` precisely so colliding type names from different documents can coexist. A
validator that silently accepts two structurally different enums under one name will
mis-resolve every later `Enum ← String` membership check (the C2 path) — the surviving
shape wins arbitrarily by import order.

---

## 4. What Java does

Java maintains **three** enum maps (`WdlValidator.java:65-67`):

```java
private final Map<String, EnumShape> enumShapes   = new HashMap<>();
private final Map<String, WdlType>   enumValueTypes = new HashMap<>();
private final Map<String, Set<String>> enumChoiceNames = new HashMap<>();
```

and emits **three** distinct enum diagnostics, all `TYPE_MISMATCH`:

| # | Site | Condition | Message |
|---|---|---|---|
| 1 | `indexLocalEnum:608-616` | local enum vs already-indexed imported enum, shapes differ | `Enum 'X' conflicts with imported enum definition; alias imported enums to disambiguate` |
| 2 | `indexImportedEnums:432-437` | two imports, shapes differ | `Imported enum 'X' has incompatible definitions across imports; use aliases to disambiguate` |
| 3 | `indexImportedEnums:438-449` | two imports, shapes **compatible**, effective value types differ | `Imported enum 'X' has incompatible value types across imports; use aliases to disambiguate` |

Structurally important details:

- **Imports are indexed before local elements** (`WdlValidator.java:193-194` runs in the
  import pass; `indexLocalEnum` runs afterwards). Rust already matches this ordering
  (`index_top_level_contracts:1865-1869`).
- On a **compatible** duplicate, `indexLocalEnum` falls through and **overwrites** the
  entry. On an incompatible one it emits and `return`s. Rust returns early on *any*
  duplicate.
- Java routes every imported type name through `resolveImportedTypeLocalName`
  (`WdlValidator.java:454-482`), which returns the **alias** when one exists, and `null`
  for a members-import of a type that was not listed (so it is skipped entirely).

---

## 5. Divergence inventory

### 5.1 No enum compatibility check at all — the core task

As §1. Three `TODO(B1)` markers to clear: `value_type_wdl`, `choice_shapes`,
`EnumShape::is_compatible_with`.

### 5.2 Rust ignores aliases when indexing imported types

```rust
// mod.rs:1795-1800 (Standard import) and 1816-1821 (Star import)
for s in imported_doc.structs() { self.index_local_struct(s); }
for en in imported_doc.enums()  { self.index_local_enum(en); }
```

`index_local_enum` keys on `en.name` — the name **in the imported document**. Rust has no
equivalent of `resolveImportedTypeLocalName`. So:

```wdl
import "a.wdl" alias Color as ColorA
import "b.wdl" alias Color as ColorB
```

registers `Color` twice (second silently dropped), not `ColorA` and `ColorB`. **The
"use aliases to disambiguate" remedy does not work.** Shipping diagnostic 1/2/3 without
fixing this produces advice that cannot resolve the error it accompanies.

Note `mod.rs:1766-1782` *validates* that alias members exist, so the alias data is parsed
and reachable — it is simply not used for indexing.

### 5.3 Members-form imports never index structs or enums

`mod.rs:1823-1853` handles `WdlImport::Members` by indexing tasks and workflows only. Java
calls `indexImportedEnums` / `indexImportedStructs` for **all** import forms
(`WdlValidator.java:193-194`, unconditional). So after

```wdl
import { Color } from "a.wdl"
```

Rust's validator has no `Color` at all — every `Enum ← String` check against it silently
falls through. This is a **C2 correctness hole**, not only a B1 one.

### 5.4 Java's third diagnostic appears to be unreachable dead code

Structural twin of C1 §5.2. Diagnostic 3 is the `else` of `!existing.isCompatibleWith(incoming)`,
so it fires only when the shapes already matched. But:

```java
// EnumShape.from — WdlValidator.java:1084-1094
String typeText = en.getValueType() == null ? "<implicit>" : typeToWdl.apply(en.getValueType());
// choices: ordered "KEY=" + expressionToWdl(value), "<none>" when valueless
```

`isCompatibleWith` therefore requires **identical declared-value-type rendering** *and*
**identical ordered `KEY=value` renderings**. Meanwhile
`effectiveEnumValueType` = `inferEnumValueType(en)` (`WdlTypeInference.java:36-64`), which is
a **pure function of exactly those two things**: it returns the declared type if present,
otherwise folds `mergeCoercibleTypes` over the choice values.

- Declared type present in both → `isCompatibleWith` pinned the renderings equal →
  `typeToWdl(existing)` equals `typeToWdl(incoming)` → condition false. Unreachable.
- `<implicit>` in both → inference folds over choice values whose renderings are already
  pinned identical → same inferred type. Unreachable.

The only escape would be a **renderer collision**: two distinct expressions that
`expressionToWdl` renders identically but that infer different types (or two distinct
`WdlType`s that `typeToWdl` renders identically). I could not construct one.

**Consequence: master-plan Acceptance bullet 3 is, I believe, unsatisfiable as written.**
It asks for a fixture where shapes are compatible but value types differ; shape
compatibility already pins the value type.

### 5.5 Struct-side divergences (adjacent, currently passing)

| | Java | Rust |
|---|---|---|
| Error code | `TYPE_MISMATCH` | `GenericSemanticError` (`mod.rs:1615`) |
| Local-vs-imported message | `Struct 'X' conflicts with imported struct definition; alias imported structs to disambiguate` | `Struct 'X' is incompatible with imported definition` |
| Import-vs-import message | `Imported struct 'X' has incompatible definitions across imports; use aliases to disambiguate` | *(same single message)* |
| Uses `StructShape::is_compatible_with` | yes | no — rebuilt inline (`mod.rs:1604-1613`) |

No Rust test asserts the struct code or message (only `is_err()`), so aligning these is
low-risk — but it is scope beyond "enum compatibility".

---

## 6. Proposed fix

Sequenced so each step is independently verifiable.

1. **Split the indexing paths**, mirroring Java: keep `index_local_enum` for local
   declarations, add `index_imported_enum(&mut self, en: &WdlEnum, local_name: &str)`.
   This is what makes Java's two distinct messages expressible.
2. **Add `resolve_imported_type_local_name(imp, name) -> Option<String>`** mirroring
   `WdlValidator.java:454-482`, and route the Standard/Star/Members arms through it
   (fixes §5.2 and §5.3 together — they are the same missing function).
3. **Implement the comparisons** via `EnumShape::is_compatible_with`, dropping the three
   `#[allow(dead_code)]` / `TODO(B1)` markers.
4. **Match Java's overwrite-on-compatible semantics** in the local path.
5. **Fixtures** under `wdl_tests/enum_validation/`: `enum_conflict` (two imports,
   incompatible), `enum_identical` (two imports, identical → zero diagnostics),
   `enum_local_conflict` (local vs imported), `enum_aliased` (alias resolves the conflict →
   zero diagnostics).
6. **Tests** extend `rust/tests/enum_choice_validation_test.rs` per the master plan, using
   the `load_from_path_with_resolver` + `FilesystemResolver` harness from
   `import_validation_test.rs:10-25`.

Each new test to be A/B-verified against the unfixed code, per C1/C2 discipline.

---

## 7. Questions

**All five answered: full Java parity.**

| Q | Decision |
|---|---|
| Q1 | Implement Java's third diagnostic **despite §5.4 unreachability**, for structural parity. No test can prove it fires; documented as such. |
| Q2 | Alias resolution **in scope**. |
| Q3 | Members-form type indexing **in scope** (required for parity). |
| Q4 | Struct side **fully aligned** — `TypeMismatch` code, both Java messages, routed through `StructShape::is_compatible_with`. |
| Q5 | `TypeMismatch` for the new enum diagnostics, per Java. Q4 removes the temporary enum/struct code inconsistency. |

### Q1 consequence for Acceptance bullet 3

Master-plan Acceptance bullet 3 asks for a fixture proving diagnostic 3 fires. Per §5.4 no
such fixture exists. The branch is implemented but untestable; the bullet is reworded in
`updated_plan_20260928.md` to say so rather than being silently dropped.

### Original questions (retained for the record)

### Q1 — Java's third diagnostic (§5.4) looks unreachable. Implement it anyway?

- **(a)** Skip it. Implement diagnostics 1 and 2 only; record §5.4 in the code and amend
  master-plan Acceptance bullet 3.
- **(b)** Implement it for structural parity, knowing it cannot fire, and add no test.
- **(c)** I am wrong about unreachability — you know a case, and I implement it with a test.

I lean **(a)**. C1 Q2 set the precedent that we do not replicate Java's provably dead code.
But unlike C1's Float←Int (where the dead code *suppressed* correct behaviour and Rust's
live version was clearly better), here the dead branch is inert either way — so (b) is
defensible if you want the source to read like Java's. **If you pick (a), Acceptance
bullet 3 in `updated_plan_20260928.md` needs rewording; I'd do that as part of B1.**

### Q2 — Is alias resolution (§5.2) in scope for B1?

Without it, every diagnostic B1 adds recommends a remedy that does not work. With it, B1
grows by roughly one function plus rerouting three call sites.

- **(a)** In scope — B1 ships the diagnostics *and* makes the advice actionable.
- **(b)** Separate task; B1 ships diagnostics whose advice is currently ineffective.

I lean **(a)**: shipping advice that doesn't work is worse than shipping nothing, and the
function is small and directly mirrored from Java.

### Q3 — Is members-form type indexing (§5.3) in scope?

It falls out of the same `resolve_imported_type_local_name` function as Q2, so if Q2 is
(a) this is nearly free. But note it is really a **C2 hole**: `import { Color } from ...`
means enum membership checking silently does nothing today. I lean **in scope**, flagged in
the plan as a C2 follow-on. Alternatively I file it as its own task with a failing test.

### Q4 — Align the struct side (§5.5) with Java, or leave it?

Changing `GenericSemanticError` → `TypeMismatch` and splitting the message is low-risk (no
test asserts either), and would let both struct and enum paths share
`is_compatible_with`, clearing that dead-code marker too. But it is scope creep beyond
"enum compatibility".

- **(a)** Align fully (code + both messages + route through `StructShape::is_compatible_with`).
- **(b)** Route through `is_compatible_with` only (clears the marker, no behaviour change).
- **(c)** Leave entirely; file separately.

I lean **(b)** for B1 — it clears the dead code without changing observable behaviour — and
file the code/message alignment separately so it can be reviewed on its own.

### Q5 — Error code for the new enum diagnostics?

Java uses `TYPE_MISMATCH` for all three. Rust's existing *struct* conflict uses
`GenericSemanticError`. Following Java (and the master plan's Acceptance, which says
`TypeMismatch`) means enum and struct conflicts would carry **different codes** until Q4(a)
lands. Confirm `TypeMismatch` for the new enum diagnostics despite that temporary
inconsistency?

---

## 8. Risks

1. **§5.3 may change existing behaviour.** Indexing types from members-form imports means
   enums/structs that were previously invisible become visible — which can surface *new*
   diagnostics in existing fixtures. `wdl_tests/import_edge_cases/` and
   `wdl_tests/loader_imports/` are the likely places. Must run the full suite and triage,
   not reflexively skip.
2. **Alias rerouting touches struct indexing too**, so it can move struct diagnostics. The
   `struct_conflict` fixture asserts only `is_err()`, which is loose enough to hide a
   changed message but also loose enough not to break spuriously.
3. **Overwrite-on-compatible (§4)** is a real semantic change from Rust's current
   return-early. Low impact (shapes are equal by definition at that point) but worth
   stating.
4. **Do not parallelize with B2.** B2 rewrites `merge_types`, which Java's
   `inferEnumValueType` depends on; if Q1 lands as (b)/(c), the two tasks would collide.
5. Import-order dependence: with two conflicting imports, *which* shape survives is
   whichever was indexed first. Java has the same property. Tests must not assert on the
   surviving shape, only on the diagnostic.

---

## 9. Outcome

**Done.** Suite 154 → **160 passing, 0 failing**. `cargo fmt --check` clean,
`cargo clippy --all-targets -- -D warnings` clean.

### Decisions taken (all five questions answered "full Java parity")

Implemented in `rust/src/validators/mod.rs`: `EnumShape.effective_value_type`
(folding Java's third `enumValueTypes` map into a field, per C2's precedent);
`struct_shape_for` / `store_struct_shape` / `to_enum_shape` /
`effective_enum_value_type`; local-vs-imported indexing split for both structs
and enums, so Java's two distinct message families can both be expressed;
`resolve_imported_type_local_name`; and `index_imported_types` wired into **all
three** import arms.

### Tests: in-memory, not fixtures

The master plan prescribed fixtures under `wdl_tests/enum_validation/`. **Not
done, deliberately.** `wdl_tests/` is a shared cross-language corpus
(`python/wdl_tests` and `typescript/wdl_tests` are symlinks to it), and no other
implementation tests or implements this feature — Java has all three diagnostics
but no test for any; Python/TypeScript/Go have no enum shape tracking at all.
A fixture there would be read by one language while implying a conformance
expectation the other four would fail. The six new cases use a `MemoryResolver`
(a ~20-line test-local `ImportResolver`) over `load_from_str_with_resolver`.

Two incidental findings from building that harness, both **left alone** as out
of B1's scope:

1. `load_with_resolver_inner` (`src/loader.rs:138-144`) short-circuits `file:`
   URLs to `std::fs::read_to_string` and **never consults the resolver**. A
   custom resolver therefore cannot intercept `file://` imports. The tests work
   around this by using a `mem://` scheme. Whether this is intended (the
   `FilesystemResolver` would do the same thing) or a hole is worth a decision.
2. Choice-membership failures have **no distinct message** — `is_assignable_from`
   (`mod.rs:542`) returns a bool, so the caller emits the same generic
   `"Cannot assign String to type 'Color'"` as any other mismatch. This limits
   how precisely those cases can assert.

### A/B verification

Every new test was run against a mutation that should break it. Three distinct
mutations were needed — reverting B1 alone leaves three of the six vacuous:

| Test | Mutation that makes it fail |
|---|---|
| `rejects_incompatible_imported_enums_without_alias` | revert B1 → no diagnostic at all |
| `rejects_local_enum_conflicting_with_imported_enum` | revert B1 → no diagnostic at all |
| `accepts_valid_choice_on_members_imported_enum` | revert B1 → `"Red"` wrongly rejected |
| `accepts_incompatible_imported_enums_when_aliased` | drop alias resolution from the `Standard` arm |
| `accepts_identical_imported_enums` | force `EnumShape::is_compatible_with` to `false` |
| `rejects_unknown_choice_on_members_imported_enum` | **none found** — see below |

The last one passes with or without the fix: with no shape indexed, `Color ←
String` falls through to the plain type check and *both* `"Red"` and `"Purple"`
are rejected, so only the *accept* half of the pair is load-bearing. Kept as the
other half of the membership contract, with a comment saying exactly this rather
than letting it look like proof.

The alias test is the clearest illustration of why revert-only A/B is
insufficient: pre-B1 there are **no** enum diagnostics, so "expect zero
diagnostics" passes trivially. It only becomes meaningful against the
alias-resolution mutation — which it detects, and which no other test does.

### Risks: outcome

Risks 1 and 2 (§8) did **not** materialize — members-form type indexing and alias
rerouting caused zero changes to existing tests. Risk 3 (overwrite-on-compatible)
is now pinned by `accepts_identical_imported_enums`. Risk 5 (import-order
dependence) was honoured: no test asserts on the surviving shape.

### Follow-ups filed, not fixed

- `processors::base::infer_enum_value_type` (`src/processors/base.rs:271`)
  diverges from Java `WdlTypeInference.java:47-50`: Rust **skips** valueless
  choices, Java treats them as `String` and merges. Only reachable from the
  unreachable diagnostic 3, so it changes nothing today, but it is a real
  parity gap and touching it would move processor behaviour.
- The two loader/message findings above.
- Master-plan Acceptance bullet 3 reworded in `updated_plan_20260928.md` rather
  than dropped, per §7.

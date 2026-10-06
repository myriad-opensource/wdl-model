# Task B4 Plan — `infer_type` does not propagate optionality

> **STATUS: INVESTIGATION COMPLETE — TASK PREMISE INVALIDATED. AWAITING DECISIONS.**
>
> B4 as written in `updated_plan_20260928.md:463-512` describes a bug that does
> not exist. All four claimed "missing optionality producers" are already at
> Java parity, and Java implements none of the rewrapping the task asks for.
>
> The investigation did, however, find **two genuine Rust-behind-Java gaps** and
> a **one-line fix** that clears one of them with zero regressions. This plan
> proposes re-scoping B4 onto those.
>
> No source changes have been made. All probes below were run against a clean
> tree and removed afterwards.

---

## 1. Executive summary

| | |
|---|---|
| **B4's premise** | `infer_type` fails to propagate optionality; C1's guard is therefore inert. |
| **Reality** | `infer_type` propagates optionality correctly and identically to Java. C1's guard is inert because the *spec corpus contains no triggering pattern* — a test-coverage fact, not an inference bug. |
| **Genuine gaps found** | 2 spec files that Java validates cleanly and Rust rejects: `map_to_struct.wdl`, `serde_homogeneous_pair.wdl`. |
| **Cheap win found** | A one-line change (`Object` → `Unknown` fallback in `process_workflow_scatter`) fixes `serde_homogeneous_pair.wdl` **and** `serde_pair.wdl` with **zero** regressions across all 168 tests. |
| **Biggest discovery** | **Java never validates valid spec examples at all.** Its spec-example tests only *parse* them; only `_fail` files are validated. Java rejects 13 of the 17 files on Rust's `P1_INFERENCE_GAP` skip list — it just never looks. |

---

## 2. Findings

### Finding 1 — all four claimed gaps are already at Java parity

The master plan (`:481-486`) lists four producers where "an optional `actual`
ought to arise and currently does not." Each was checked against both sources:

| Claimed gap | Java | Rust | Verdict |
|---|---|---|---|
| `Variable` must preserve declared optional flag | `scopeTypes.get(name)` — `WdlExpressionValidator.java:286-292` | `self.scope_types.get(name).cloned()` — `validators/mod.rs` `Variable` arm | **parity; already works** |
| `MemberOp` struct / call-output types | `outputTypes.get(member)` then `memberTypes.get(member)` — `:339-359` | same lookups, same order | **parity** |
| `IdxOp` indexing | returns `memberType()` / `valueType()` unwrapped, no rewrap — `:328-337` | `*arr.member_type` / `*map.value_type` | **parity** |
| Scatter/conditional rewrapping | **Java does not implement this at all** | Rust does not either | **parity** |

Positive proof that `Variable` already propagates optionality: C1's own suite,
`rust/tests/optional_assignability_test.rs` (13 tests), depends on it — e.g.
`Int? x = 1; Float y = x` is rejected (`:71-78`) and `Int? x = 1; Int y = x` is
rejected (`:144-146`). Those tests pass today.

Java has **no** optional-rewrapping code anywhere. `grep -n
"setOptional|withOptional|isOptional()"` across `java/.../validators/` returns
only `rewriteTypeAliases` (which *preserves* existing flags,
`WdlValidator.java:579-598`), `WdlValidator.java:647,684`,
`WdlExpressionValidator.java:205,208`, and C1's own guard at `:701`.

### Finding 2 — the master plan misdiagnosed why C1's guard is inert

The plan reasons: the guard never fires (320 calls, 46 with an optional type,
**0** with an optional `actual`) *because* inference drops optionality.

That inference is wrong. Inference is fine (Finding 1). The instrumentation ran
over the **spec corpus**, which contains no `T? x = …; T y = x` shaped
declaration on that path. This is a **corpus-coverage** observation and belongs
to D1/D3, not to an inference fix. Chasing it as an inference bug would produce
a change with no defensible test.

### Finding 3 — **Java never validates valid spec examples**

`java/src/test/java/org/openwdl/wdl/model/v1/WdlV11SpecExamplesTest.java:53-76`
(`testParseSpecExample`) calls `WdlV1Loader.load(wdlContent)` /
`WdlV1Loader.load(wdlContent, filePath.toUri())` — **no validator argument**. It
asserts only that parsing succeeds. The validator is used *only* in
`testParseAndValidateFailSpecExample` (`:81-86`), which runs exclusively over
`_fail.wdl` files. Confirmed identical in `WdlV12SpecExamplesTest.java:67-68,95`
and `WdlV13SpecExamplesTest.java:70-71,97`.

Consequences:

1. Rust's `spec_validation_test.rs` is **stricter than anything Java has**. Its
   header comment (`:1-5`) claims it "mirrors Java's
   `WdlV1{1,2,3}SpecExamplesTest.testParseSpecExample`" — accurate for the
   `_fail` half, **inaccurate** for the valid half. Rust's parse-only
   `spec_parse_test.rs` is the real mirror.
2. `P1_INFERENCE_GAP` is **not** a Java-parity gap list. Its doc comment
   (`:60-61`) says "Every entry here should be removable once P1 lands and Rust
   inference matches Java." That is false: matching Java would not remove most
   of them, because Java fails them too.

### Finding 4 — empirical Java vs Rust, all 17 skipped files

Both sides run the base validator on source loaded **without** a base URI
(matching `spec_validation_test.rs`'s `load_from_str`). Java side run via a
throwaway `B4Probe.java` against `java/target/classes` + antlr4-runtime 4.13.2;
Rust side via a throwaway integration test. Both probes have been deleted. v1_1
column shown; v1_2/v1_3 were identical in every case.

| File | Java | Rust |
|---|---|---|
| `allow_nested.wdl` | FAIL (3) | FAIL (1) |
| `chunk_array.wdl` (v1_2/3) | FAIL | FAIL |
| `main.wdl` | FAIL (2) | FAIL (1) |
| `map_to_array.wdl` | FAIL `Declaration 'aout' …` | FAIL `Cannot assign Array[Int] to 'Array[Array[Int]]'` |
| **`map_to_struct.wdl`** | **PASS** | **FAIL** `Cannot assign Map[String, Int] to type 'Words'` |
| `nested_scatter.wdl` | FAIL (4) | FAIL (2) |
| `non_empty_optional.wdl` | PASS | PASS |
| `pair_to_array.wdl` | PASS | PASS |
| **`serde_homogeneous_pair.wdl`** | **PASS** | **FAIL** `Call input 'int_strings' … 'Pair[String,String]'` |
| `serde_pair.wdl` | FAIL `as_map expects Array[Pair[K,V]]` | FAIL `Call input 'to_tail' …` (**different cause**) |
| `serialize_map.wdl` | FAIL `Call input 'args' …` | FAIL `Call input 'args' …` (same cause) |
| `test_conditional.wdl` | FAIL | FAIL |
| `test_keys.wdl` | FAIL | FAIL |
| `test_map_ordering.wdl` | FAIL | FAIL |
| `test_range.wdl` | FAIL | FAIL |
| `test_scatter.wdl` | FAIL | FAIL |
| `test_values.wdl` (v1_2/3) | FAIL | FAIL |

**Rust is behind Java on exactly two files.** Eleven more are shared
Java+Rust limitations (the scatter/conditional-rewrapping cluster). Two already
pass on both sides and are removable from the skip list today.

### Finding 5 — the doc comment's categorisation of the skip list is wrong

`spec_validation_test.rs:42-45` attributes `map_to_array.wdl`,
`pair_to_array.wdl` and `test_map_ordering.wdl` to "weak `ArrayLit`/`MapLit`/
`PairLit` element inference — P1 Task 1.6", i.e. the thing **B2 fixed**. Only
`pair_to_array.wdl` was actually that. `map_to_array.wdl` and
`test_map_ordering.wdl` fail with `Cannot assign Array[Int] to
'Array[Array[Int]]'` — a textbook scatter-rewrapping signature, same as the
cluster at `:34-41`.

Also, `:51-53` documents `placeholder_coercion.wdl` as a skip-list entry, but
that file **is not in the array** (`:62-80`). Stale comment.

### Finding 6 — root cause of the `serde_homogeneous_pair.wdl` gap

```wdl
input { Map[String, String] int_strings }
scatter (pair in as_pairs(int_strings)) {
  call serde_int_strings { input: int_strings = pair }   # expects Pair[String,String]
}
```

- **Java** passes *vacuously*: `processWorkflowScatter`
  (`WdlValidator.java:876-881`) never binds `pair`, so `scopeTypes.get("pair")`
  is `null`, `inferType` returns `null`, and `isAssignableFrom` short-circuits
  to `true` at `WdlExpressionValidator.java:252-253`.
- **Rust** binds `pair` (`validators/mod.rs:2314-2327`), which is *better*, but
  the fallback when the collection type can't be inferred is wrong:

  ```rust
  let elem_ty = match coll_ty {
      Some(WdlType::Array(arr)) => *arr.member_type,
      _ => WdlType::Primitive(WdlPrimitiveType::new(WdlPrimitiveKind::Object)),  // :2319
  };
  ```

  `infer_function_type` (`:430-448`) has no arm for `AsPairs`, so `coll_ty` is
  `None` → `pair` is bound to **`Object`** → `Pair[String,String] ← Object`
  fails.

`Object` is a *concrete, wrong* type asserted where nothing is known. The
correct value is `WdlType::Unknown`, which `is_type_assignable` already treats
as compatible in both directions (`:502-504`) — reproducing Java's `null`
semantics exactly, while keeping Rust's extra strictness whenever the collection
type *is* known.

This is not speculative: the existing design anticipates it. `infer_type`'s doc
comment (`:304-313`) already says `Unknown` exists for, among other things,
"`Variable` reading a scatter binding whose collection was `[]`", and
`demote_unknown` (`:460-465`) already collapses a bare `Unknown` to `None` at
the inference boundary so the fix cannot leak `Array[Unknown]` into literal
folding.

**Measured** (mutation applied to a clean tree, full suite run, then reverted):

- `serde_homogeneous_pair.wdl` → PASS (all 3 versions)
- `serde_pair.wdl` → PASS (all 3 versions) — *Java still fails this one*
- Full suite: **168 passed, 0 failed.** No regressions.

### Finding 7 — root cause of the `map_to_struct.wdl` gap

```wdl
Words map_coercion = { "a": 10, "b": 11, "c": 12 }   # Words is a struct
```

Java's `isAssignableFrom(WdlType, WdlExpression)`
(`WdlExpressionValidator.java:200-256`) recurses *structurally over the
expression* before falling back to type-level comparison:

| Java line | Rule |
|---|---|
| `:210-215` | struct type-ref ← `StructLit` / `ObjectLit` / `MapLit` → `isStructAssignableFromExpression` |
| `:225-233` | `Array` ← `ArrayLit`, per element |
| `:234-244` | `Map` ← `MapLit`, per key and value |
| `:245-250` | `Pair` ← `PairLit`, per component |
| `:251-255` | fallback: `inferType`, `null` → `true`, else `isTypeAssignable` |

`isStructAssignableFromExpression` (`:790-836`) evaluates each map key to a
string, requires the key set to **exactly equal** the struct's member set, and
recurses per member.

Rust's `is_assignable_from` (`validators/mod.rs:590-623`) has only the
null/None short-circuit, the enum-choice check, and the `inferType` fallback. It
has **no struct-literal walk at all** — `grep` for `StructLit` in
`src/validators/` returns three hits, none of them assignability. So
`{ "a": 10, … }` infers `Map[String, Int]`, which is not assignable to
`TypeRef("Words")`.

Note the asymmetry this creates today: `Words literal_syntax = Words { a: 10 }`
is accepted by Rust *for the wrong reason* — `infer_type(StructLit)` returns
`TypeRef("Words")` unconditionally (`:373-377`), so name equality alone passes,
with no member checking. Adding Java's walk would make Rust both **more
permissive** (map coercion accepted) and **stricter** (malformed struct literals
rejected). The stricter half is the risky half; see §6.

### Finding 8 — three incidental divergences (not B4 work; for F1)

1. **Unresolvable call target.** Java registers an *empty* output set
   (`WdlValidator.java:870-871`, `contract == null ? Set.of() : …`), so every
   member access on it errors `'x' is not an output field of call 'y'`. Rust
   deliberately registers nothing so member checks are skipped
   (`validators/mod.rs:2302-2305`). This is why Java reported 3 errors on
   `allow_nested.wdl` and Rust 1. Only reachable when a callable can't be
   resolved. Rust's behaviour is arguably better; Java's is arguably noisier.
2. **`as_map` argument check.** Java rejects `serde_pair.wdl` with `as_map
   expects Array[Pair[K,V]]`. Rust's `check_as_map` (`:813-828`) only checks for
   duplicate keys. Since `serde_pair.wdl` is a **normative valid** spec example,
   Java's error looks like a Java false positive — candidate for `java/TODO.md`,
   not for Rust to replicate.
3. **Call name bound as `Object`.** `validators/mod.rs:2308-2311` inserts the
   call name into `scope_types` as `Object`; Java never puts call names in
   `scopeTypes`. Same class of mistake as Finding 6 and a latent
   false-positive source for any bare reference to a call name. Not currently
   triggered by any test.

---

## 3. Proposed re-scope of B4

B4's stated work is void. I propose replacing it with the following, in order:

| Item | What | Risk | Unblocks |
|---|---|---|---|
| **B4.1** | `process_workflow_scatter`: `Object` → `Unknown` fallback | very low (measured: 0 regressions) | `serde_homogeneous_pair.wdl`, `serde_pair.wdl` |
| **B4.2** | Prune `P1_INFERENCE_GAP`: remove `non_empty_optional.wdl`, `pair_to_array.wdl` (already pass), plus B4.1's two | none | 4 files now validated |
| **B4.3** | Rewrite the `P1_INFERENCE_GAP` doc comment to reflect Findings 3/4/5 | none | stops the next reader being misled |
| **B4.4** | Add struct-literal/object-literal/map-literal → struct walk to `is_assignable_from` (Java `:210-215` + `:790-836`) | **medium** — adds strictness; see §6 | `map_to_struct.wdl` |
| **B4.5** | Correct the B4 section of `updated_plan_20260928.md` in place | none | — |

Out of scope, handed to F1: Finding 8 (all three), and the structural question
of whether Rust should adopt Java's centralised expression-recursive
`isAssignableFrom` shape (Java `:225-250`) rather than Rust's current scattered
equivalents — notably the per-element array check at `validators/mod.rs:2168`.

**Explicitly NOT proposed:** scatter/conditional output rewrapping. It would
unblock 11 files and is genuine WDL-spec conformance, but **Java does not
implement it**, so it directly contradicts the standing "stay close to Java"
directive. It needs its own task and an explicit decision. See Q2.

---

## 4. Detail — B4.1

`rust/src/validators/mod.rs:2317-2320`:

```rust
 let elem_ty = match coll_ty {
     Some(WdlType::Array(arr)) => *arr.member_type,
-    _ => WdlType::Primitive(WdlPrimitiveType::new(WdlPrimitiveKind::Object)),
+    // The collection type is unknown (e.g. a function with no return-type
+    // arm in `infer_function_type`). Bind `Unknown` rather than asserting a
+    // concrete `Object`: `is_type_assignable` treats `Unknown` as compatible
+    // in both directions, which reproduces Java's behaviour of not binding
+    // the scatter variable at all (`WdlValidator.java:876-881` →
+    // `scopeTypes.get` is null → `isAssignableFrom` short-circuits true).
+    _ => WdlType::Unknown,
 };
```

Whether `WdlPrimitiveKind` / `WdlPrimitiveType` imports become unused must be
re-checked after the edit (they are used elsewhere in the function's module, so
probably not).

## 5. Detail — B4.4

Add to `is_assignable_from`, positioned **after** the null/None short-circuit and
**before** the enum check (matching Java's order at `:204-224`):

- If `expected` is a `TypeRef` naming a known **struct** (not enum) and `expr`
  is `StructLit` | `ObjectLit` | `MapLit`, delegate to a new
  `is_struct_assignable_from_expr`.
- That helper mirrors `isStructAssignableFromExpression` (`:790-836`):
  - `StructLit` / `ObjectLit` → collect `name → value` entries.
  - `MapLit` → `eval_expr` each key; any non-`Str` key ⇒ `false`.
  - Key set must **equal** the struct's member set (Java uses
    `Set.equals`, so both missing and extra members are rejected).
  - Recurse `is_assignable_from(member_type, member_expr)` for each.

Open sub-question: Java's exact-equality rule means a struct literal omitting an
**optional** member is rejected. That is Java's decision and I propose to copy
it, but it is worth noting as a known-strict behaviour.

## 6. Risk — B4.4 adds strictness

Today `Words w = Words { a: 10 }` (missing `b`, `c`) is accepted by Rust,
because `infer_type(StructLit)` returns `TypeRef("Words")` with no member check.
B4.4 would reject it. Before landing, I will check whether any existing struct
validation already covers member completeness elsewhere (and therefore whether
this is a genuine new check or a duplicate), and run the full suite plus the
spec corpus for fallout. If fallout is non-trivial I will stop and report rather
than widen scope.

## 7. Test strategy

In-memory only (`load_from_str`) per the standing rule — `wdl_tests/` is the
shared cross-language corpus and gets no new fixtures.

- **B4.1**: new tests in a scatter-focused file covering (a) un-inferable
  collection ⇒ no false positive on a downstream call input; (b) *inferable*
  collection ⇒ a genuinely bad element type is **still rejected** (proves the
  change didn't just disable checking).
- **B4.4**: map-literal → struct accepted; wrong member type rejected; missing
  member rejected; extra member rejected; non-string key rejected.
- **A/B discipline**: every new test must be shown to **fail** against unfixed
  code. Per B2's lesson, I will also use targeted mutations, not just revert —
  and will specifically avoid the `Array[T] a = [...]` shape, which is decided by
  the per-element check at `:2168` rather than by inference.
- B4.2 is self-verifying: removing a skip-list entry makes
  `spec_validation_test.rs` validate the file for real.
- `rust/tests/optional_assignability_test.rs` (13 C1 tests) must stay green.
- `cargo fmt --check` and `cargo clippy --offline --all-targets -- -D warnings`
  clean.

---

## 8. Questions

**Q1 — Re-scope.** Do you accept replacing B4's stated work with B4.1–B4.5
(§3)? *Recommendation: yes.* The original work is void (Findings 1–2), and this
substitutes measured, Java-grounded items for it.

**Q2 — Scatter/conditional rewrapping.** This is the single biggest real gap:
11 spec files, and it's correct per the WDL spec. But **Java doesn't implement
it**, so doing it means deliberately going *beyond* the reference. Three
options:
  - (a) leave it; record in `java/TODO.md` that Java has the same hole; *(most
    consistent with "stay close to Java")*
  - (b) open it as a new task now;
  - (c) hand it to F1 to decide during the full parity audit. *Recommendation:
    (a) + (c)* — document it both places, decide in F1, don't bundle it into B4.

**Q3 — B4.4 scope.** Take B4.4 now (adds strictness, medium risk, §6), or defer
it to F1 alongside the broader "centralise `is_assignable_from` like Java"
question? *Recommendation: take it now* — it is the only remaining file where
Rust is strictly behind Java, and leaving it means B4 closes with a known
regression-vs-Java still open.

**Q4 — Java's spec-example blind spot (Finding 3).** Rust validates valid spec
examples; Java doesn't. Should I add that to `java/TODO.md` as a recommended
Java test-coverage improvement? It would likely surface 13 genuine Java
failures. *Recommendation: yes* — it is the highest-value single item found in
this investigation, and it explains why so much of the "P1 gap" list was
mislabelled.

**Q5 — Skip-list audit.** Should B4.3 also re-derive the *whole* 17-entry
categorisation from the measured data in Finding 4 (replacing the current
P1-task-based grouping), or just fix the three inaccuracies (Finding 5) and
leave the structure? *Recommendation: full re-derive* — the current grouping is
organised around P1 task numbers that no longer map cleanly, and I now have
per-file measured causes for both languages.

---

## 9. Corrections owed to `updated_plan_20260928.md`

To be applied under B4.5 once decisions land:

- `:471-479` — the "`infer_type` almost never propagates optionality" diagnosis
  is wrong (Findings 1–2).
- `:481-486` — all four bullets are already at parity.
- `:495-499` — the scatter-binding divergence is real, but the prescription is
  incomplete: the problem is not *whether* Rust binds, it's *what* it binds when
  the collection type is unknown (Finding 6).
- `:500-501` — "Expect fallout" is wrong for the re-scoped work; B4.1 measured
  zero.
- `:503-508` — all three acceptance criteria are unachievable as stated.

---

## 10. Probe hygiene

Three throwaway artefacts were created and **all have been deleted**:
`rust/tests/zz_scratch_b4_probe.rs`, `rust/b4probe_scratch/B4Probe.java`, and
`rust/target/b4probe/`. The one-line B4.1 mutation was applied, measured, and
manually reverted (sandbox blocks `git checkout`'s index write). `git status`
and `git diff --stat` confirm the tree is clean apart from the untracked
`.context` plan files.

A fourth, `rust/b4probe_scratch/Probe.java`, was created during execution to
re-verify the Java-side claims independently of the investigation notes. Also
deleted.

---

## 11. Outcome

> **STATUS: DONE.** Suite **192 passing, 0 failing** (168 baseline → 192).
> `cargo build`, `cargo fmt --check`, and
> `cargo clippy --all-targets -- -D warnings` all clean.

### What landed

All in `rust/src/validators/mod.rs` unless noted.

| Item | Change | Tests |
|---|---|---:|
| B4.1 | `process_workflow_scatter` fallback `Object` → `Unknown` | 7 |
| B4.2/B4.3 | `P1_INFERENCE_GAP` pruned 17 → 12 and doc comment re-derived (`tests/spec_validation_test.rs`) | — |
| B4.4 | Struct-literal assignability walk in `is_assignable_from` | 12 |
| Blocker 2 | `import_type_alias_map`, `rewrite_type_aliases`, `to_imported_struct_shape` | 5 |
| B4.5 | Corrections to `updated_plan_20260928.md`; `java/TODO.md` Part 2 | — |

**Nothing from the original §Problem was implemented**, because Finding 1
established there was nothing to fix. See the B4 STATUS banner in
`updated_plan_20260928.md` for the corrections owed.

### Blockers and their resolutions

**Blocker 1 — Java rejects struct literals omitting an optional member.**
Copying Java's key-set-equality rule would have regressed `test_struct.wdl` and
`import_structs.wdl`. User decision: **leave Rust permissive, file the Java bug.**
Rust now enforces "unknown members rejected, omissions permitted"; the spec's
actual rule also requires *required* members to be present, which neither
implementation enforces. Written up in `java/TODO.md` Part 2 §2.

**Blocker 2 — Rust lacked Java's `rewriteTypeAliases`.** User decision:
**implement it.** Done, with 5 in-memory import tests.

### Correction to this plan's own evidence

§Finding 7 and the first draft of the `keyed_entries_match_members` doc comment
both claimed `incomplete_struct_fail.wdl` pins the required-member rule "from
the other side" via its `# error! missing required account_number` comment.
**That is wrong.** The file writes its struct literal with quoted string keys
(`Person { "name": "Sam", ... }`), which the grammar rejects — struct-literal
keys must be `IDENTIFIER`. It dies at parse time in *both* implementations and
never reaches semantic validation, so it passes the `_fail` suites for the wrong
reason. **Nothing in the corpus exercises the required-member rule.** The code
comment was corrected; a new fixture would be needed to test it.

### A/B verification

Every one of the 24 new tests was confirmed to fail against unfixed code using a
**targeted mutation**, not a revert. This mattered: the obvious whole-branch
mutation for B4.4 is insufficient, because with the dispatch branch removed a
map literal is unassignable to a struct by type comparison alone, so four
`map_literal_*` tests keep passing for the wrong reason. Five distinct mutations
were needed to isolate all 12:

| Mutation | Tests that bite |
|---|---|
| Remove the `is_assignable_from` struct-literal branch | 5 |
| Adopt Java's key-set equality | 2 (both omission tests) |
| Defeat the entry value check | 3 |
| Soften the non-string-key rejection | 1 |
| Defeat *both* unknown-key rejections | 2 |
| Remove the struct-literal name check | 1 |

Each test's doc comment records which mutation makes it bite, and notes where a
test does *not* bite on the obvious mutation.

**One rule has no biting test.** The explicit `contains_key` guard in
`keyed_entries_match_members` is redundant for parser-produced ASTs: the
`is_some_and` lookup in the fold already rejects unknown keys that carry a
value, and `loader.rs:2733-2736` always sets `value: Some(..)`. It uniquely
catches only a *valueless* unknown entry, reachable solely by hand-constructing
the AST. Kept — it mirrors Java's structure and is correct — but recorded here
as uncovered rather than claimed as tested.

### Scope additions beyond the plan

- **Two tests added during A/B verification** for the struct-literal *name*
  check (`:690-697`), which the drafted test file left entirely uncovered.
- **`spec_validation_test.rs`'s file header was corrected.** It claimed to
  mirror `WdlV1{1,2,3}SpecExamplesTest.testParseSpecExample`; per Finding 3 that
  method runs no validator, so only the `_fail` half mirrors Java. The real
  mirror of the valid half is `spec_parse_test.rs`.
- **Two skip-list entries were stale, not fixed.** `non_empty_optional.wdl` and
  `pair_to_array.wdl` already passed before B4; confirmed by reverting both B4
  fixes and observing only three files regress (`map_to_struct`,
  `serde_homogeneous_pair`, `serde_pair`).

### Independently re-verified during execution

The investigation's Java-side claims were re-measured from source and by running
Java, rather than carried forward:

- `testParseSpecExample` constructs no validator — read at
  `WdlV11SpecExamplesTest.java:53-74`, `:81-85`, `:45-47`.
- All 12 remaining skip-list files fail Java's validator, each with a
  rewrapping-shaped diagnostic; `serialize_map.wdl` fails at the call-input
  site, as the new doc comment claims.
- `test_struct.wdl` is rejected by Java (v1_1 and v1_2).
- `serde_pair.wdl` fails Java on `as_map expects Array[Pair[K,V]]`.
- `processWorkflowInput` (`WdlValidator.java:775-786`) never calls
  `validateBoundDeclaration`, unlike its two siblings — a *fourth* Java defect,
  not previously recorded, which masks the optional-member bug on
  `import_structs.wdl`.

### Handed to F1

Seeded into the F1 divergence table in `updated_plan_20260928.md`:
scatter/conditional output rewrapping (deferred by user decision); the
unresolvable-call-target divergence; the latent `Object` call-name binding at
`validators/mod.rs:2308-2311`; and the intentional optional-member divergence.

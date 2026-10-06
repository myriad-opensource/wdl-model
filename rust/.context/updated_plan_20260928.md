# Updated Plan — 2026-09-28

## Context

This plan supersedes the *priority ordering* of `p0_plan.md`, `p1_plan.md`, and
`p2_plan.md`. It does not replace their task content — where a task below
overlaps an existing plan, the existing plan is cited and should be followed for
implementation detail.

It was written after actually **building and running both test suites**, which
surfaced four problems that static source review had missed. The full-suite
baseline as of this date:

| Suite | Command | Result |
|---|---|---|
| Rust | `cargo test --offline` | **133 / 133 pass, 0 failures** |
| Rust (HTTP) | `cargo test --features http-resolver` | **did not run** — needs crates.io |
| Rust lint | `cargo clippy -- -D warnings` | **FAILS — 12 errors** |
| Java | `mvn -o -B test` | **658 tests, 0 failures**, 3 sandbox-only errors |

Test-count comparison, for calibration:

| | Java | Rust |
|---|---:|---:|
| Spec-example cases | 536 (one per file) | 9 (aggregate) |
| Everything else | 122 | 122 (+2 doc-tests) |

Excluding spec examples the suites are at **exact numeric parity**. The port's
problem is not test volume — it is build integrity, dead code hiding unimplemented
checks, and a handful of type-system rules.

### Guiding principle

Every task below is justified by **observed behavior**, not by reading. Where a
claim came from a build log or a test run, the evidence is quoted inline. Do not
start a task without first reproducing its evidence.

---

## Priority tiers

- **A — Build integrity.** The build and lint gates are lying. Nothing else can be
  trusted until they are honest. *Do these first.*
- **B — Dead code masking unimplemented checks.** Three pieces of validator
  machinery are compiled, warned about, and never called. They make gaps look
  implemented.
- **C — Type-system correctness.** Two silent wrong-answer bugs, neither of which
  appears in any existing plan.
- **D — Test fidelity.** The spec suite does not assert what its name implies.
- **E — Developer environment.** `mvn test` fails out of the box.

---

# Tier A — Build integrity

## Task A1 — Fix ANTLR4 codegen in `build.rs`

**Priority: highest.** Until this is fixed, the Rust parser is an unverifiable
artifact and the reserved-keyword divergence (below) cannot be resolved either way.

### Problem

Every `cargo build` emits:

```
warning: wdl-model@0.0.1: ANTLR4 codegen failed; falling back to pre-generated grammar files
```

Codegen has **never run**. `rust/src/grammar/*.rs` (906 KB across 6 files) is a
hand-maintained checked-in snapshot. Nothing in the build verifies it against
`rust/antlr4/v1/*.g4`. Java regenerates from the same grammar on every build via
`antlr4-maven-plugin`, so the two implementations can silently diverge — which is
plausibly how the reserved-keyword grammar difference went unnoticed.

### Evidence

Reproduce the root cause directly:

```bash
cd rust
java -jar antlr4-rust-tool.jar -Dlanguage=Rust -o /tmp/antlrtest -visitor antlr4/v1/WdlV1Parser.g4
# error(114): WdlV1Parser.g4:3:23: cannot find tokens file antlr4/v1/WdlV1Lexer.tokens
# warning(125): implicit definition of token KEYWORD_VERSION in parser   (x ~40)
```

`WdlV1Parser.g4` line 3 declares `options { tokenVocab=WdlV1Lexer; }`. That
requires `WdlV1Lexer.tokens`, which only exists **after** the lexer is generated.
`build.rs:95–108` passes both `.g4` files to a single tool invocation with
`-lib antlr4/v1`, and the tool resolves `tokenVocab` against `-lib` *before*
generating the lexer. The `.tokens` file is emitted into the `-o` scratch dir, not
into `-lib`, so it is never found.

Note the failure is partly silent by design: `build.rs:119–135` already documents
that "the tool exits 0 even when it fails to produce complete output, e.g.
`error(114): cannot find tokens file`". That guard is why the build doesn't break —
it just permanently falls back.

### Fix

In `rust/build.rs`, split the single invocation at `L95–108` into **two sequential
invocations**, and point the parser's `-lib` at the directory containing the
freshly generated `.tokens` file:

1. **Lexer pass** — generate `WdlV1Lexer.g4` into `scratch_dir`. This produces
   `WdlV1Lexer.tokens` alongside the `.rs` output.
2. **Locate** the emitted `WdlV1Lexer.tokens` (reuse the existing `find_file`
   helper at `L20–33` — the tool may nest output).
3. **Parser pass** — generate `WdlV1Parser.g4` with `-lib <dir containing
   WdlV1Lexer.tokens>` instead of `-lib antlr4/v1`.

Then tighten the failure handling:

- Treat a non-zero exit from **either** pass as a hard failure, not a fallback.
- Keep the existing `GENERATED_FILES` completeness check (`L124–135`) but make a
  missing file a **hard error** too, not a `return`.
- Retain the genuine skip conditions only: JAR absent (`L55–58`), grammar
  submodule absent (`L62–68`), Java absent (`L72–80`). Those three are legitimate
  "no toolchain available" cases; a *failed* codegen is not.

Keep the `WdlV1ParserParserContext` → `WdlV1ParserContext` post-processing step
(`L147–153`) unchanged.

### Acceptance

- `cargo build` completes with **no** `cargo:warning=ANTLR4 codegen` line.
- `git diff --stat rust/src/grammar/` after a clean build is reviewed by hand.
  Expect one of two outcomes, and **record which in the commit message**:
  - *No diff* — the checked-in snapshot was accurate; codegen is now a guard
    against future drift.
  - *A diff* — the snapshot had drifted. Re-run the full suite; any newly failing
    test is a real pre-existing bug that the stale parser was masking.
- Deliberately corrupting a `.g4` file causes `cargo build` to **fail**, not warn.

### Follow-up unlocked

Once codegen is trustworthy, resolve the **reserved-keyword divergence**: the Rust
grammar accepts reserved keywords as identifiers via `anyIdentBase`; Java rejects
them. Four Java `rejectsReservedKeywordAs*` tests are deliberately inverted into
Rust `accepts_reserved_keyword_as_*` (documented at `tests/loader_test.rs:274–281`).
Two implementations of the same language currently disagree on what parses. This
needs a **spec ruling**, then whichever side is wrong gets corrected — it is not a
patch either implementation should apply unilaterally.

**Effort:** ~0.5 day, plus however long the grammar-diff review takes.

---

## Task A2 — Make `make lint-rust` pass

### Problem

`rust/Makefile:12–13` defines `lint: cargo clippy -- -D warnings`. It currently
**fails with 12 errors**. The lint gate has never been green, so it catches
nothing.

Worse, two of the twelve are `clippy::approx_constant`, which is **deny-by-default** —
`cargo clippy --all-targets` fails even without `-D warnings`.

### Evidence

```
$ cargo clippy --offline --all-targets
   2 error: approximate value of `f{32, 64}::consts::PI` found   (tests/processor_test.rs)
   2 warning: unnecessary use of `splitn`                        (validators/mod.rs:1947, 1996)
   2 warning: method `is_compatible_with` is never used          (validators/mod.rs:74, 87)
   1 warning: variants `ImportStandard`, `ImportStar`, `ImportMembers`, `StructMember`
              are never constructed                              (loader.rs:325–331)
   1 warning: method `merge_types` is never used                 (validators/mod.rs:359)
   1 warning: method `find_enum_idx` is never used               (loader.rs:941)
   1 warning: field `value_type_wdl` is never read               (validators/mod.rs:82)
   1 warning: this loop could be written as a `while let` loop
   1 warning: this boolean expression can be simplified
   1 warning: redundant closure
   1 warning: method `from_str` can be confused for the standard trait
              method `std::str::FromStr::from_str`
   1 warning: unused manifest key: toolchain                     (Cargo.toml)
error: could not compile `wdl-model` (test "processor_test") due to 2 previous errors
```

### Fix

Split by category — **do not blanket-`#[allow]`**:

1. **`approx_constant` in `tests/processor_test.rs`** — a test uses a literal like
   `3.14`/`3.14159` as sample WDL data. Change the literal to something not
   approximating π (e.g. `2.5`) so the test's intent is unchanged.
2. **`needless_splitn` at `validators/mod.rs:1947` and `:1996`** — apply the
   suggested `.split('.')`. Both are extracting a call-input root key; behavior is
   identical.
3. **Mechanical lints** (`while let`, boolean simplification, redundant closure) —
   apply as suggested.
4. **`should_implement_trait` on `from_str`** — `WdlVersion::from_str` shadows
   `std::str::FromStr::from_str`. Either implement the real trait (preferred —
   `WdlVersion` already derives `Ord`/`Display`, so `FromStr` completes the set) or
   rename to `parse_version`. If implementing the trait, keep the inherent method
   as a thin wrapper so existing callers don't break.
5. **`unused manifest key: toolchain`** in `rust/Cargo.toml` — `toolchain` is not a
   Cargo key. If the intent was to pin a toolchain, move it to a
   `rust/rust-toolchain.toml` file; otherwise delete the key.
6. **Dead code** (`is_compatible_with` ×2, `merge_types`, `find_enum_idx`,
   `value_type_wdl`, the four `StackItem` variants) — **do not silence these here.**
   They are Tier B. Task A2 is complete only after B1–B3 land.

### Acceptance

- `cd rust && make lint` exits 0.
- `cargo clippy --all-targets -- -D warnings` exits 0.
- No new `#[allow(dead_code)]` or `#[allow(clippy::...)]` attributes were added.

**Effort:** ~0.5 day for items 1–5; gated on Tier B for item 6.

---

## Task A3 — Add CI

> **⚠ §Problem below is FALSE (verified 2026-10-02).** `.github/workflows/`
> exists and contains `build.yml` and `audit.yml`, **copied unmodified from an
> unrelated project (`zenith`)** — user-confirmed. They trigger on branch
> `master` while this repo's default is `main`, so they have almost certainly
> never executed. Had they run, every job would fail: there is no root
> `Cargo.toml` (the crate is in `rust/`), `--features nvidia` does not exist
> here, `actions/checkout@v2` does not fetch the `wdl-grammar` submodule that
> `build.rs` hard-requires, and no job installs the JDK `build.rs` also
> hard-requires. Additionally `override: true` with `toolchain: stable` defeats
> the 1.95.0 pin in `rust/rust-toolchain.toml`, and `cargo clippy` without
> `-D warnings` cannot fail. `actions-rs/*` is archived.
>
> **A3 is a rewrite, not a greenfield task, and needs re-scoping before it is
> started.** The §Fix requirements below remain valid as requirements. This is
> the **ninth** time this document has been wrong about verifiable repo state;
> see `tools/parity/F1_plan.md` §1 and §10.

### Problem

There is **no `.github/` directory**. Nothing runs the test suites automatically.
Every issue in this plan — a broken lint gate, never-executed HTTP tests, a
permanently-failing codegen step — is a direct consequence of no one being told.

### Fix

Add a workflow that, per language, runs build → test → lint. For Rust
specifically it must:

- Run `make spec_examples` first (the root `Makefile:37–38` already encodes this
  dependency for `test-rust`).
- Run `cargo test` **and** `cargo test --features http-resolver`, so the 4 gated
  HTTP resolver tests actually execute (see Task D2).
- Run `cargo clippy --all-targets -- -D warnings` as a **required** check.
- Fail the build on any `cargo:warning=ANTLR4 codegen` line in the build output —
  a regression guard for Task A1.

For Java, pin JDK 11 explicitly (see Task E1).

### Acceptance

- A PR that reintroduces any Tier A or Tier B issue is blocked by CI.

**Effort:** ~0.5 day.

---

# Tier B — Dead code masking unimplemented checks

Each of these compiles, emits a warning on every build, and is **never called**.
The danger is that the code *looks* implemented on inspection. For each, the
decision is binary: **wire it up or delete it.** Do not `#[allow(dead_code)]`.

## Task B1 — `EnumShape::is_compatible_with` and `value_type_wdl` are dead

> **STATUS: DONE.** Suite went 154 → 160 passing, 0 failing (6 new cases in
> `rust/tests/enum_choice_validation_test.rs`). The §Problem analysis below was
> accurate. Two §Acceptance bullets were **wrong** and are corrected in place
> below: the "incompatible value types" diagnostic is **unreachable** (see
> `B1_plan.md` §5.4), and the prescribed `wdl_tests/enum_validation/` fixtures
> were **not** created — see the revised bullets for why.
>
> Scope grew beyond the original §Fix, all approved: alias resolution for
> imported type names (`resolve_imported_type_local_name`), type indexing for
> **members-form** imports (previously indexed no types at all — a latent C2
> hole), and full Java alignment of the *struct* path's code and messages.

**This is `p0_plan.md` Task 2.2, and it is worse than "not done".**

### Problem

```rust
// validators/mod.rs:81–89
struct EnumShape {
    value_type_wdl: String,   // ← written, never read
    choices: Vec<String>,
}
impl EnumShape {
    fn is_compatible_with(&self, other: &EnumShape) -> bool {   // ← never called
        self.value_type_wdl == other.value_type_wdl && self.choices == other.choices
    }
}
```

`index_local_enum` (`L1593–1621`) faithfully computes `value_type_wdl` and stores
it. Nothing ever reads it. Cross-import enum compatibility is not "partially
implemented" — the data is **collected and discarded**.

Contrast `StructShape::is_compatible_with` (`L73–77`), also dead, but there the
equivalent check *is* genuinely performed inline at `index_local_struct:1574`
(`"Struct '{}' is incompatible with imported definition"`). Structs work; enums
do not.

### Fix

Implement the enum half of `p0_plan.md` Task 2.2:

- In `index_local_enum`, on a duplicate name (currently an early `return` at
  `L1594–1596`), compare the incoming shape against the indexed one via
  `is_compatible_with`. On mismatch emit `WdlErrorCode::TypeMismatch`, mirroring
  the struct path at `L1574`.
- Apply the same comparison in the import-processing loop in `validate_imports`
  (`L1623+`) for enums arriving from different imports.
- **Java reference:** grep `enumChoiceNames` and the enum branch of
  `indexCallableContract` in `WdlValidator.java`.

**Note:** this task depends on Task C2 — `choices` is currently populated with a
format that makes any comparison unreliable. Land C2 first.

### Inherited from C2 (decided, deferred here)

C2 §7 Q4 deferred one piece of Java parity into this task. Java keeps a **third**
enum map that Rust does not have at all:

```java
// WdlValidator.java:66
private final Map<String, WdlType> enumValueTypes = new HashMap<>();
```

It serves two purposes:

1. **Deciding enum-ness.** `isEnumTypeReference` is
   `enumValueTypes.containsKey(structName(type))`
   (`WdlExpressionValidator.java:879`). Rust uses `enum_shapes.contains_key`,
   which is equivalent today because both maps are written on the same line —
   **no action needed**.
2. **The cross-import value-type conflict check** (`WdlValidator.java:439-449`),
   which emits *"Imported enum 'X' has incompatible value types across imports;
   use aliases to disambiguate"*. Rust has **no equivalent**. This is a distinct
   diagnostic from the shape-mismatch error in §Fix above, and Java emits both.

Adding the map in C2 would have left it write-only until this task — precisely
the dead-code situation Tier B exists to eliminate — so it lands here. Note that
Java reaches the value-type check **only** when `isCompatibleWith` has already
passed (it is the `else` branch at L438), so the two diagnostics are mutually
exclusive.

Note also that C2 populated `EnumShape.value_type_wdl` with Java's `<implicit>`
sentinel, so the rendered value-type comparison is already parity-correct; what
is missing is the `WdlType`-level map and the second error site.

### Acceptance

- Two imports supplying incompatible `Color` enums produce one `TypeMismatch`.
- Two imports supplying *identical* `Color` enums produce zero diagnostics.
- ~~Two imports supplying shape-compatible `Color` enums with **differing value
  types** produce the distinct "incompatible value types" `TypeMismatch`.~~
  **Revised: unsatisfiable — no such fixture exists.** Java's third diagnostic
  (`WdlValidator.java:438-449`) is the `else` of `!isCompatibleWith(...)`, but
  `isCompatibleWith` already pins both the declared value-type rendering *and*
  every ordered `NAME=value` rendering, and `effectiveEnumValueType` is a pure
  function of exactly those two. Two shapes that compare compatible therefore
  **cannot** differ in effective value type. The branch is implemented for
  structural parity (per Q1) and commented as unreachable; it is untestable by
  construction. Full derivation in `B1_plan.md` §5.4. This is the structural
  twin of the C1 §5.2 finding.
- ~~New fixtures under `wdl_tests/enum_validation/`.~~ **Revised: no fixtures
  added.** `wdl_tests/` is a *shared* corpus consumed by all five
  implementations (`python/wdl_tests` and `typescript/wdl_tests` are symlinks to
  it). No other implementation tests — or implements — cross-import enum
  compatibility: Java has the diagnostics but no test for any of them, and
  Python/TypeScript/Go have no enum shape tracking at all. A fixture there would
  be read by exactly one language while implying a conformance expectation the
  other four would fail. The cases instead use an in-memory `ImportResolver`
  (`MemoryResolver`) over `load_from_str_with_resolver`, keeping B1 entirely
  within `rust/`. Promoting these to the shared corpus remains available as a
  deliberate all-languages decision.
- `rust/tests/enum_choice_validation_test.rs` **was created by C2** with 8
  membership cases; B1 extends it with the cross-import cases rather than
  creating it. ✅
- `is_compatible_with`, `value_type_wdl`, and `choice_shapes` no longer carry
  `#[allow(dead_code)]` / `TODO(B1)` markers, and none appear in clippy output. ✅

**Effort:** ~1 day.

---

## Task B2 — `merge_types` is dead

> **✅ COMPLETE (2026-09-30).** See `rust/.context/B2_plan.md` for the plan and
> its §13 Outcome. 168 tests passing (160 + 8 new). **This closes Task A2** —
> zero `#[allow(dead_code)]` remain in the crate.
>
> That plan also corrects two errors below — the Java reference in §Problem is
> the wrong function, and §Fix omits a fourth `mergeTypes` call site (the
> ternary) — and answers the deferred empty-literal question (`[]` infers
> `Array[<unknown member>]`). The §"Inherited from C1" subsection below was
> **split out as Task B4**; it was not done here.

**This is `p1_plan.md` Task 1.5, and it is worse than "not widened".**

### Problem

```rust
// validators/mod.rs:359 — warning: method `merge_types` is never used
fn merge_types(&self, a: Option<WdlType>, b: Option<WdlType>) -> Option<WdlType>
```

`p1_plan.md` Task 1.5 describes this as "currently returns `a` if either direction
is assignable; never widens `Int + Float` to `Float`". That understates it: the
function is **orphaned**. No type merging happens anywhere in the crate.

The consequence is in `infer_type` (`L235–331`): the `ArrayLit` arm (`L251–258`)
and `MapLit` arm (`L259–272`) sample **only the first entry** and fall back to
`String`. So:

- `Array[Int] a = []` → inferred `Array[String]` → false `TypeMismatch`
- `[1, 2.5]` → inferred `Array[Int]` → false `TypeMismatch` against `Array[Float]`

Java folds every entry through `mergeCoercibleTypes`
(`WdlTypeInference.inferLiteralExpressionType` L294–326).

### Fix

Implement `p1_plan.md` Task 1.5 + 1.6 together — they are one change:

1. Rewrite `merge_types` per `p1_plan.md` Task 1.5 steps 1–5 (identity →
   a-accepts-b → b-accepts-a → `{Int,Float}` widens to `Float` → `None`).
2. Rewrite the `ArrayLit` and `MapLit` arms of `infer_type` to fold **all**
   entries through it (keys and values separately for maps).
3. **Resolve the open question in `p1_plan.md` Task 1.6** about the empty-literal
   fallback. `p1_plan.md` flags `Array[String]` as "likely wrong" but does not
   decide. Check `WdlTypeInference.inferLiteralExpressionType` L294–326 for what
   Java returns for `[]` and match it. Record the answer in the code comment —
   this question has now been deferred twice.

### Acceptance

- `[1, 2.5]` infers `Array[Float]`.
- `Array[Int] a = []` produces zero diagnostics.
- `merge_types` no longer appears in clippy output.
- Regression tests added to `rust/tests/type_assignability_matrix_test.rs`
  (`p1_plan.md` Task 1.7).

### Inherited from C1 (measured, deferred here)

> **➡️ SPLIT OUT AS TASK B4 (2026-09-30).** This subsection is a different
> concern from literal widening — different arms, different failure mode,
> different tests. It was **not** done as part of B2. See Task B4 below.

C1 added the optional → non-optional guard to `is_type_assignable`, but measured
that it **never fires** on the current corpus: across the whole suite there were
320 calls, 46 involving an optional type, and **0** with an optional `actual`.

The cause is upstream of C1 and belongs to this task: **`infer_type` almost never
propagates optionality.** `infer_function_type` → `Find` returning `String?`
(`validators/mod.rs:377`) is the only literal producer of an optional type in the
whole inference path. These producers should be audited as part of B2, since each
is a place where an optional `actual` ought to arise and currently does not:

- `Variable` — via `scope_types`; must preserve the declared optional flag.
- `MemberOp` — struct member and call-output types.
- `IdxOp` — indexing.
- Scatter/conditional rewrapping: inside `if {}` a call output is `T?`. This
  overlaps the "scatter/conditional output rewrapping" cluster already listed in
  `rust/tests/spec_validation_test.rs:34–41` as a P1 gap.

Until this lands, `rust/tests/optional_assignability_test.rs` is the **only**
thing exercising C1's guard. Widening `merge_types` must not regress those 13
tests — in particular, merging `T` and `T?` must yield `T?`, never `T`.

**Effort:** ~1 day.

---

## Task B4 — `infer_type` does not propagate optionality

> **STATUS: DONE — but the task as written below was void.** The investigation
> (`rust/.context/B4_plan.md`) found that **all four "missing optionality
> producers" in §Problem are already at exact Java parity.** The diagnosis was
> wrong: C1's guard is not inert *because* `infer_type` drops optionality; it is
> inert because the spec corpus contains no triggering pattern. That is a
> coverage issue (D1/D3), not an inference bug. Nothing in §Problem was
> implemented, because there was nothing to fix.
>
> B4 was re-scoped onto measured items and landed those instead. Suite **192
> passing, 0 failing** (168 → 192; +24 tests, all A/B-verified by targeted
> mutation). See §Outcome in `B4_plan.md`.
>
> **What actually landed** (`rust/src/validators/mod.rs`):
> - **Scatter binding `Object` → `Unknown`.** `process_workflow_scatter`'s
>   fallback asserted a concrete `Object` when the collection type could not be
>   inferred, which then failed real assignability checks. `Unknown` reproduces
>   Java's null semantics. Unblocked `serde_homogeneous_pair.wdl` and
>   `serde_pair.wdl`. 7 tests (`scatter_binding_test.rs`).
> - **Struct-literal assignability walk.** `is_assignable_from` now recurses
>   over struct/object/map *literals* against a struct target, mirroring Java's
>   `isStructAssignableFromExpression`. This is what makes map coercion to a
>   struct legal, and it is the only place struct literal members get type-checked
>   at all. Unblocked `map_to_struct.wdl`. 12 tests
>   (`struct_literal_assignability_test.rs`).
> - **Import type-alias rewriting.** Rust had no counterpart to Java's
>   `rewriteTypeAliases` / `toImportedStructShape`. Added. 5 tests
>   (`import_type_alias_rewrite_test.rs`).
> - **Skip-list prune and rewrite** (`rust/tests/spec_validation_test.rs`): 17 →
>   12 entries.
>
> **Deliberate divergence from Java, user-approved.** Java's
> `keyedEntriesMatchExpectedMembers` compares literal key sets to member sets for
> *equality*, so it rejects any literal omitting an optional member. That is a
> Java bug — the normative `test_struct.wdl` omits optional `String? username`
> and says so in a comment, and Java's own validator rejects the file. Rust
> permits omissions. Written up in `java/TODO.md` Part 2.
>
> **The headline finding, which invalidates a premise used throughout this
> plan: Java never validates valid spec examples.**
> `WdlV11SpecExamplesTest.testParseSpecExample` (`:53-74`) calls
> `WdlV1Loader.load(content)` with **no validator**; only `_fail.wdl` files are
> validated (`:81-85`). Same in v1_2/v1_3. Measured consequence: **Java rejects
> 13 of the 17 files on Rust's `P1_INFERENCE_GAP` skip list.** That list was
> therefore never a Java-parity gap list, and its old doc comment ("removable
> once Rust inference matches Java") was false. `spec_validation_test.rs` is
> **stricter than anything Java has.** Four further Java defects found and
> written up in `java/TODO.md` Part 2.
>
> **Handed to F1:** scatter/conditional output rewrapping (all 12 remaining
> skip-list entries share this single root cause; Java has the identical gap, so
> closing it means going *beyond* the reference implementation — user chose to
> defer); unresolvable-call-target divergence; Java's `as_map` false positive;
> the latent `Object` call-name binding at `validators/mod.rs:2308-2311`.
>
> **Corrections to the text below** — retained unedited as a record, but do not
> act on it:
> - `:481-486` — all four bullets are **wrong**. `Variable`, `MemberOp`, `IdxOp`
>   and the scatter/conditional rewrapping are each already at Java parity.
> - `:471-479` — the causal claim ("the cause is upstream") is **wrong**; see
>   the banner above.
> - `:495-499` — correctly identifies the scatter-binding divergence, but
>   mis-states the stake. Resolved: Rust keeps its extra strictness when the
>   collection type *is* known (Go does the same), and falls back to `Unknown`
>   only when it is not.
> - `:500-501` — "expect fallout" did not materialise; the guard stayed inert
>   because the corpus does not exercise it.
> - `:503-508` — the acceptance criteria are unmeetable as written, since they
>   presuppose bugs that do not exist. Superseded by §Outcome in `B4_plan.md`.

**Split out of B2 (2026-09-30, user-approved).** B2 covered literal type
widening; this covers optionality propagation. They share a function and nothing
else.

### Problem

C1 added the optional → non-optional guard to `is_type_assignable`, but measured
that it **never fires** on the current corpus: 320 calls across the whole suite,
46 involving an optional type, and **0** with an optional `actual`.

The cause is upstream: **`infer_type` almost never propagates optionality.**
`infer_function_type` → `Find` returning `String?` (`validators/mod.rs:413`) is
the only literal producer of an optional type in the whole inference path. Each
of the following is a place where an optional `actual` ought to arise and
currently does not:

- `Variable` — via `scope_types`; must preserve the declared optional flag.
- `MemberOp` — struct member and call-output types.
- `IdxOp` — indexing.
- Scatter/conditional rewrapping: inside `if {}` a call output is `T?`. This
  overlaps the "scatter/conditional output rewrapping" cluster already listed in
  `rust/tests/spec_validation_test.rs:34–41` as a P1 gap.

### Constraints

- `rust/tests/optional_assignability_test.rs` (13 tests) is currently the
  **only** thing exercising C1's guard. Do not regress it.
- B2 established that `merge_types` yields `T?` when merging `T` with `T?`,
  inherited from Java's ordering of the two `isTypeAssignable` probes. Any
  change here must preserve that.
- B2 also found that `process_workflow_scatter` (`validators/mod.rs:2309`) binds
  the scatter variable's type into `scope_types`, whereas Java's
  `processWorkflowScatter` (`WdlValidator.java:876-881`) **does not bind it at
  all**. Resolve that divergence here or hand it to F1 — but decide explicitly,
  because it determines whether scatter bindings can carry optionality.
- Expect fallout. Unlike B2 (which surfaced none), making optionality real will
  activate a guard that has so far been inert across 320 call sites.

### Acceptance

- Instrumenting `is_type_assignable` across the suite records a non-zero count
  of calls with an optional `actual`.
- Each of the four producers above has an A/B-verified regression test.
- The 13 C1 tests still pass.

**Dependency:** B2 (landed).

**Effort:** ~1 day + triage.

---

## Task B3 — Dead loader scaffolding

> **STATUS: DONE.** Pure deletion — 35 lines removed, 0 added in
> `rust/src/loader.rs`. Suite **160 passing, 0 failing** (unchanged, as intended).
> The §Problem and §Fix analysis was accurate: deletion was correct, and the
> "reviewer identifies a grammar path" escape hatch below was not needed.
>
> Scope grew by one item: **`drain_while_declaration`** (`loader.rs:783`) was
> also dead — a bare `#[allow(dead_code)]`, no `TODO`, referenced nowhere,
> dating to `e96c8f4` ("through phase 5"). It was absent from both this task's
> inventory and A2's. Deleted here (approved), since leaving it would have meant
> declaring "dead loader scaffolding" removed while a piece of it survived.
>
> Note the in-code comments **contradicted** this task and were wrong:
> `loader.rs:329` said the variants were *"Kept for B3, which wires them up"*.
> Nothing needed wiring — each job was already done by a different working
> mechanism (imports build directly onto `document.elements`; struct members use
> `find_struct_idx` + `struct_at_mut`; enums use a drain pattern rather than
> struct's find-index pattern, which is why `find_enum_idx` was redundant by
> design). Full table in `B3_plan.md` §2.

### Problem

```
warning: variants `ImportStandard`, `ImportStar`, `ImportMembers`, and
         `StructMember` are never constructed   (loader.rs:325–331)
warning: method `find_enum_idx` is never used   (loader.rs:941)
```

Four `StackItem` variants and one lookup helper are unreachable. Imports and
struct members are evidently handled by another path.

### Fix

Confirm no path constructs them (the compiler already asserts this), then
**delete** them. Unlike B1/B2 there is no missing behavior here — imports and
struct members demonstrably work, since `import_validation_test.rs` (21 cases) and
`processor_test.rs::supports_local_struct_and_enum_introspection_helpers` pass.

If deletion turns out to be wrong — i.e. a reviewer identifies a grammar path that
*should* be populating them — that is a genuine loader bug and should be split into
its own task with a failing test first.

### Acceptance

- Variants and method removed; ~~suite still 133/133~~ **suite still 160/160**
  (the 133 figure predates C1/C2/B1). ✅
- No dead-code warnings remain from `loader.rs`. ✅ — `loader.rs` now carries
  **zero** `#[allow(dead_code)]`.

**Effort:** ~0.25 day.

### Dead-code inventory after B3

Exactly **one** `#[allow(dead_code)]` remains in the whole crate: `merge_types`
(`validators/mod.rs:423`), owned by **Task B2**.

Task A2 §Fix item 6 says A2 "is complete only after B1–B3 land", listing
`is_compatible_with` ×2, `merge_types`, `find_enum_idx`, `value_type_wdl`, and
the four `StackItem` variants. All are now resolved **except `merge_types`** — so
**A2 closes when B2 lands**, not when B3 did.

---

# Tier C — Type-system correctness

**Neither task appears in `p0_plan.md`, `p1_plan.md`, or `p2_plan.md`.** Both are
silent wrong-answer bugs: the validator returns a confident, incorrect result.

## Task C1 — `is_type_assignable` never rejects optional-into-non-optional

> **STATUS: DONE.** See `rust/.context/C1_plan.md` for the full write-up.
>
> The §Problem analysis below was accurate — including item 2, which correctly
> predicted the outer-optionality holes in the compound arms. The **§Acceptance
> triage prediction was wrong**: the fix produced **zero** spec-suite fallout.
> Instrumentation recorded 320 calls to `is_type_assignable`, 46 involving an
> optional type, and **0** with an optional `actual`, so the guard never fires on
> the current corpus. Suite went 141 → 154 passing (13 new tests in
> `rust/tests/optional_assignability_test.rs`), 0 failing.
>
> **Actual effort: ~0.25 day, no triage.** The reason the guard is inert is an
> upstream gap — `infer_type` almost never propagates optionality — now tracked
> under **B2**.
>
> Two adjacent divergences were investigated and **deliberately left alone**, both
> against the "follow Java" default, on evidence:
> - Rust's `String ← File/Directory` arm is required by the normative spec example
>   `placeholder_coercion.wdl`; removing it breaks 4 tests. The four sibling
>   implementations lack it but never notice, because their spec suites validate
>   only `_fail.wdl` files.
> - Rust's `Float ← Int` promotion works; Java/Python/TypeScript have it nested in
>   an unreachable `componentType() != componentType()` branch. Rust matches Go
>   and the spec table here.

### Problem

Java's `isTypeAssignable` applies this as its **second** rule, before any coercion:

```java
// WdlExpressionValidator.java L701–703
if (!expected.isOptional() && actual.isOptional()) return false;
```

Rust has **no such arm**. `is_type_assignable` (`validators/mod.rs:374–455`)
contains exactly one optionality arm, and it handles the opposite direction:

```rust
// L407–411 — optional EXPECTED, non-optional actual: strip and re-check
(e, a) if e.is_optional() && !a.is_optional() => { ... }
```

Two distinct failure paths follow:

1. **Coercion arms fire before any optionality test.** The `Int → Float` arm
   (`L381–385`) and the `String → File/Directory` arms (`L389–404`) match on
   `primitive_kind` alone. `Float x = <Int? expr>` and `File f = <String? expr>`
   are both wrongly accepted.
2. **Compound arms recurse without checking the outer flag.** `Array` (`L414`),
   `Map` (`L419`), `Pair` (`L425`), and `TypeRef` (`L433`) all destructure and
   recurse into children. `Array[Int] ← Array[Int]?` reaches `L414`, recurses on
   `Int ← Int`, and returns `true`.

### Fix

Insert the guard immediately after the `expected == actual` early return at
`L376–378` and **before** the `match` at `L379`:

```rust
if !expected.is_optional() && actual.is_optional() {
    return false;
}
```

Placing it before the match is what makes both failure paths go away at once.

Then verify the existing arm at `L407–411` is still reachable and still correct —
it should now only handle optional-expected, which is its stated purpose.

### Acceptance

- `Array[Int] a = <Array[Int]? expr>` produces `TypeMismatch`.
- `Float f = <Int? expr>` produces `TypeMismatch`.
- `File f = <String? expr>` produces `TypeMismatch`.
- `Int? a = <Int expr>` still produces **zero** diagnostics (the L407 arm).
- **Run the full spec suite.** This tightens a rule that has always been loose;
  expect previously-passing spec examples to start failing. Each one is either a
  real bug being caught or an over-correction — triage individually, do not
  reflexively add to a skip list.

**Effort:** ~0.5 day for the fix, ~1 day for spec-suite triage.
*(Superseded — actual: ~0.25 day, zero triage. See the status block above.)*

---

## Task C2 — Enum choice membership compares against `"NAME=value"` strings

### Problem

`index_local_enum` builds `choices` with **two different formats** depending on
whether a choice has a value:

```rust
// validators/mod.rs:1602–1613
let choices: Vec<String> = en.elements.iter().map(|c| {
    if let Some(v) = &c.value {
        format!("{}={}", c.name, expression_to_wdl(v))   // ← "RED=\"r\""
    } else {
        c.name.clone()                                    // ← "RED"
    }
}).collect();
```

`is_assignable_from` then tests **bare-name membership against that same list**:

```rust
// validators/mod.rs:469–477
if let Some(enum_shape) = self.enum_shapes.get(&tr.reference_name) {
    if let EvalValue::Str(s) = self.eval_expr(expr) {
        return enum_shape.choices.iter().any(|c| c == &s);
    }
}
```

So for `enum Color[String] { RED = "r", GREEN = "g" }`, the assignment
`Color c = "RED"` compares `"RED"` against `["RED=\"r\"", "GREEN=\"g\""]` and
**fails**. Every valued enum rejects its own valid choice names. Valueless enums
happen to work, which is why no test catches this.

Java keeps the two concerns in separate indices: `enumChoiceNames` (bare names,
built by `enumChoiceNameSet`) drives the membership test; the rendered
name+value shape is used only for cross-import compatibility.

### Fix

Mirror Java's separation. In `EnumShape`, replace the single `choices` field with
two:

- `choice_names: Vec<String>` — bare names only. Used by `is_assignable_from`.
- `choice_shapes: Vec<String>` — the existing `"NAME=value"` rendering. Used only
  by `is_compatible_with` (Task B1).

Update `index_local_enum` to populate both, `is_assignable_from:472` to test
against `choice_names`, and `EnumShape::is_compatible_with` to compare
`choice_shapes` (plus `value_type_wdl`).

### Acceptance

- `enum Color[String] { RED = "r" }` with `Color c = "RED"` → **zero** diagnostics.
- Same enum with `Color c = "PURPLE"` → one `TypeMismatch`.
- Valueless `enum Color { RED, GREEN }` behavior unchanged.
- Covered by the new `rust/tests/enum_choice_validation_test.rs` from Task B1.

**Ordering:** land this **before** Task B1 — B1's compatibility check is
meaningless until the two concerns are separated.

**Effort:** ~0.5 day.

---

# Tier D — Test fidelity

## Task D1 — `spec_parse_test.rs` asserts almost nothing

### Problem

The three tests are named `all_v1_N_spec_examples_parse_without_panic`, and that is
literally all they check. `check_no_panic` (`tests/spec_parse_test.rs:24–49`)
discards the result:

```rust
let result = std::panic::catch_unwind(|| {
    let _ = load_from_path(path);   // ← parse errors thrown away
});
```

**493 spec files are effectively unverified.** A parse regression that returns
`Err` instead of panicking is invisible.

Java's counterpart asserts three things:

1. Non-`_fail.wdl` files **parse successfully**.
2. `_fail.wdl` files **actually fail**, modulo an explicit allowlist
   (`failsThatShouldParseOkV1_3`, 10 entries;
   `parseFailuresExpectedWithReservedKeywordsV1_3`, 4 entries).
3. **`assertImportMapsPopulated(doc, filename)`** — `importedDocuments` is
   non-empty and `importedDocuments.size() == importStatements.size()`.

Rust has **no import-map assertion anywhere**. That is precisely the invariant most
at risk, because Rust's import de-dup cache is per-document
(`doc.imported_documents.contains_key`) where Java's `loadedById` is global across
the whole import tree — a diamond import is re-parsed once per parent.

### Fix

Rewrite `spec_parse_test.rs` to Java's contract:

1. Assert `load_from_path` returns `Ok` for non-`_fail.wdl` files.
2. Assert it returns `Err` for `_fail.wdl` files, with an explicit exception list
   ported from Java's two allowlists. Keep the reserved-keyword entries separate
   and comment them as blocked on Task A1's follow-up.
3. Add an `assert_import_maps_populated` helper and call it on every successfully
   loaded document.

Note `spec_validation_test.rs` is in better shape than expected — it already runs
6 tests including `all_v1_N_fail_examples_rejected_by_base_validator`. Leave it
alone apart from the skip-list review below.

### Acceptance

- The three parse tests fail if any non-`_fail` spec example stops parsing.
- The import-map assertion passes, or reveals a genuine caching bug — if the
  latter, fix the cache to be global (`p2_plan.md` has no task for this; add one).
- Review the `VALIDATOR_FALSE_POSITIVE` skips in `spec_validation_test.rs`
  (`placeholder_none.wdl`, `test_select_first.wdl`). These are flagged in
  `phase4_java_parity_audit.md` item 7 as likely genuine Rust-only validator bugs
  (over-eager `select_first`/`None` constant folding) and have been deferred twice.
  They should be bugs with tests, not skips.

**Effort:** ~1 day.

---

## Task D2 — HTTP resolver tests have never run

### Problem

`HttpResolver`, `HttpFetcher`, and `ReqwestFetcher` are all
`#[cfg(feature = "http-resolver")]`, and `rust/Cargo.toml` sets `default = []`.
`rust/Makefile:9–10` runs a bare `cargo test`. The 4 gated tests in
`resolver_test.rs` are **never executed by any target**.

Confirmed: `cargo test --offline --features http-resolver` fails to even build
(`failed to download base64 v0.22.1`).

Related parity note: Java's `WdlV1Loader.load(File)` defaults to
`new WdlImportResolverApacheHttp()`, so `import "https://…"` works out of the box.
A Rust consumer on default features gets `UnsupportedProtocol` with no
discoverable remedy.

### Fix

1. Add a `test-all-features` target to `rust/Makefile` running
   `cargo test --all-features`, and wire it into CI (Task A3).
2. Document the feature flag prominently in the crate README (Task E2) — this is a
   real behavioral divergence from Java, not just a packaging detail.

### Acceptance

- CI executes all 4 HTTP resolver tests.
- The README states that HTTP imports require `features = ["http-resolver"]`.

**Effort:** ~0.25 day.

---

## Task D3 — Per-file spec granularity

Lower priority than D1 — this is reporting quality, not correctness.

Currently 536 Java per-file cases map to 9 Rust aggregate tests, so a failure
reports one line per version rather than naming the file. Implement
`p2_plan.md` Task 8.1 (`build.rs`-generated case list, or `libtest_mimic`).

Secondary benefit: the Rust spec tests take **70s** (37.3s parse + 32.7s validate)
against Java's **0.71s** for the same corpus. Some of that is debug-profile Rust vs
JIT, but ~100× is large enough to suspect the per-document import cache noted in
D1. Per-file cases would let this be measured.

**Effort:** ~1 day.

---

# Tier E — Developer environment

## Task E1 — `mvn test` fails out of the box

### Problem

The shell environment exports `JAVA_HOME=~/.asdf/installs/java/zulu-javafx-8.86.0.25`
(Java 8), while the asdf shim resolves `java` to `temurin-11.0.27+6` as
`.tool-versions` specifies. Maven honors `JAVA_HOME`, so it runs on Java 8 and
`antlr4-maven-plugin:4.13.2` dies:

```
UnsupportedClassVersionError: org/antlr/v4/Tool has been compiled by a more recent
version of the Java Runtime (class file version 55.0), this version of the Java
Runtime only recognizes class file versions up to 52.0
```

Anyone cloning this repo hits it.

### Fix

Make the Java build independent of the ambient `JAVA_HOME`. Options, in order of
preference:

1. Add `maven.compiler.release` / toolchain enforcement to `java/pom.xml` via the
   `maven-enforcer-plugin` `requireJavaVersion` rule, so the failure is an
   immediate, legible "needs JDK 11+" instead of a class-file-version stack trace.
2. Export the asdf-resolved `JAVA_HOME` from `java/Makefile` so `make test-java`
   works regardless of the caller's environment.
3. Document the requirement in `java/README.md`.

Do at least 1 and 2.

### Acceptance

- `make test-java` succeeds in a shell with `JAVA_HOME` pointing at a JDK 8.

**Effort:** ~0.25 day.

### Note on the 3 Java test errors

The 3 `WdlImportResolverTest` errors observed in this run
(`Could not initialize plugin: MockMaker`) are **sandbox artifacts** — the Mockito
inline mock maker could not self-attach its ByteBuddy agent, and surefire could not
create `/var/folders/.../surefire-bvaisvil`. **Not a code defect; no action.**
Re-verify outside a sandbox before filing anything.

---

## Task E2 — Rust is undocumented and unannounced

### Problem

- No `rust/README.md`. Every other language has one.
- The root `README.md` "Language And Ecosystem Libraries" list names Go, Java,
  Python, TypeScript — **not Rust**.
- The root `Makefile` `package` target covers go/java/python/typescript but not
  rust.

### Fix

Write `rust/README.md` following the structure of `java/README.md`, and add Rust
to the root README list. Include:

- The `http-resolver` feature-flag caveat (Task D2).
- Any intentional deviations from Java — currently the reserved-keyword grammar
  divergence, pending Task A1's follow-up ruling.

This subsumes `p2_plan.md` Task 9's `PARITY.md`; prefer a "Parity and known
deviations" section in the README over a separate file, so it is actually read.

**Effort:** ~0.5 day.

---

## Task E3 — `make format` means the opposite thing in Rust

### Problem

Every other language's `format` target **mutates** source. Rust's only **checks**
it, and hides the mutating form behind a differently-named target:

| Language | `lint` | `format` |
|---|---|---|
| Go | `go vet -unreachable=false ./wdl/...` | `gofmt -w ./wdl/*.go` - **applies** |
| Java | `mvn spotless:check` | `mvn spotless:apply` - **applies** |
| Python | `ruff check src tests` | `ruff format src tests` - **applies** |
| TypeScript | `npm run lint` | `npm run format` - **applies** |
| **Rust** | `cargo clippy --all-targets -- -D warnings` | `cargo fmt --check` - **checks only** |

Rust additionally defines `format-fix: cargo fmt`, which no other language has.

The root `Makefile` aggregates these:

```make
format: format-go format-java format-python format-typescript format-rust
```

So `make format` at the repo root reformats four languages and then **fails**
if Rust has any drift, instead of fixing it. The aggregate target cannot
succeed on a repo that needs formatting - which is precisely when someone would
run it. This is why Rust's drift went unnoticed long enough to reach 49 hunks
across 16 files (see `A2_plan.md` §8, Follow-up 1).

### Evidence

- `go/Makefile:27-28`, `java/Makefile` (`format:`), `python/Makefile:65-66`,
  `typescript/Makefile:72-73` - all apply.
- `rust/Makefile` - `format: @cargo fmt --check`, `format-fix: @cargo fmt`.
- Root `Makefile` - `format:` and `lint:` fan out to the per-language targets.

### Fix

Make Rust follow the house convention, exactly as Java does:

```make
lint:
	@cargo clippy --all-targets -- -D warnings
	@cargo fmt --check

format:
	@cargo fmt
```

Java is the closest precedent and puts its formatting **check** in `lint`
(`mvn spotless:check`) and its formatting **application** in `format`
(`mvn spotless:apply`). Doing the same in Rust means:

- `make format` applies everywhere, including from the root aggregate.
- `make lint` is the single gate that fails on unformatted code, matching Java.
- `format-fix` is dropped - it becomes a duplicate of `format`.

### Scope note

The fix is confined to `rust/Makefile`. **No change to the root `Makefile` or to
any other language is required** - the root target already calls `format-rust`,
which already delegates to `rust`'s `format`. Only the meaning of that one
target changes.

### Acceptance

- `make format` in `rust/` reformats in place and exits 0.
- `make lint` in `rust/` fails on either a clippy finding **or** formatting drift.
- Root `make format` completes successfully on a drifted tree.
- `rust/README.md` (Task E2), if written by then, documents the targets.

**Dependency:** none, but land it **after** the formatting backlog is cleared
(done, post-A2), otherwise `make lint` immediately goes red for a reason
unrelated to the change.

**Effort:** ~0.1 day.

---

# Tier F — Parity assurance

## Task F1 — Full Java↔Rust parity audit

> **SUPERSEDED BY `tools/parity/F1_plan.md` (2026-10-02).** F1 has been
> re-scoped and re-planned in its own document. Two changes make this section
> obsolete rather than merely stale:
>
> - **Scope (user decision, Q1).** F1 is no longer Java↔Rust. It is a **five-way
>   cross-implementation conformance suite** covering `go`, `java`, `python`,
>   `rust`, and `typescript`. It therefore lives at repo root in `tools/parity/`,
>   runs as **its own PR**, and requires the rust-only constraint to be lifted.
> - **Method.** "Walk the sources and verify each claim" is inverted:
>   measurement produces the worklist, source reading only explains entries
>   already on it.
>
> Also corrected there: the effort estimate (2 d → 5.5–6.5 d), the verdict
> taxonomy (4 verdicts → `consensus` / `outlier-<lang>` / `split` / `missing` /
> `intentional`), and **Task A3's §Problem statement, which is false** — see
> `tools/parity/F1_plan.md` §10.
>
> The material below is retained for its seed list and rationale only.

**Added at user request (2026-09-30), scheduled immediately after B2.**

### Why now

Tasks B1, B2, C1, C2 were each found by *ad-hoc* inspection: someone noticed a
`#[allow(dead_code)]`, or a clippy warning, or a suspicious helper. That process
has a poor stopping rule — it finds what it trips over. Worse, during B1/B2 the
master plan itself was found to be wrong five separate times about what Java
actually does (see `B2_plan.md` §1) — and B4 raised that count to **eight**, by
invalidating its own task's entire premise (see the B4 STATUS banner).

> **Treat this document as unreliable input.** Re-derive every claim from source
> before acting on it. B4 in particular established that assertions of the form
> "Java does X, Rust does not" in these plans were frequently never measured.
> Where a claim concerns Java's *behaviour*, run Java — `java/target/classes` is
> prebuilt and a single-file source launch works without Maven; see
> `java/TODO.md` Part 2 §Verification status.

With C1 and C2 closed and B2 restoring type widening, the type-system tier is
complete and the remaining divergences are no longer discoverable by that
method. F1 replaces it with a systematic, file-by-file comparison.

### Method

Walk `java/src/main/java/com/myriad/wdl/model/**` against `rust/src/**` and
produce a single divergence table: *Java symbol → Rust counterpart → verdict*,
where verdict is one of `parity`, `divergent`, `missing`, or `intentional`.
Every `divergent`/`missing` row gets a sized follow-up task. Verify each claim
against source; do not carry forward assertions from P0/P1/P2 or from this
document without re-checking them.

### Known entries to seed the table

These are already confirmed and should be folded in rather than re-discovered:

| Divergence | Evidence | Existing task |
|---|---|---|
| **No source locations anywhere.** `add_error` (`validators/mod.rs:226`) hardcodes `WdlSemanticError::new(code, msg, 0, 0)`; every Rust diagnostic reports line 0, col 0. Java threads `WdlSourceRange` through every node. | verified | `p2_plan.md` Task 1 |
| **No DAG module.** `java/.../model/dag/WdlWorkflowDag.java` exists; `rust/src/` has no `dag`. | verified | `p2_plan.md` Task 2 |
| **No `WdlTypeInference` utility.** Java's is a distinct class from the validator's `inferType`, with different array semantics (bail vs. skip on null). | verified in `B2_plan.md` §1.1 | `p2_plan.md` Task 3 |
| **Diagnostic message text differs.** e.g. Java `"Declaration 'x' type is incompatible with expression"` (`WdlValidator.java:918-924`) vs Rust `"Cannot assign {actual} to type '{expected}'"` (`validators/mod.rs:2126-2135`). Systematic, not one-off. | verified in `B2_plan.md` §6 | — |
| **`StructLit` inference.** Rust returns `TypeRef(name)`; Java routes through `inferLiteralExpressionType` with an `Object` fallback (`WdlExpressionValidator.java:277-283`). | verified | — |
| **`infer_enum_value_type` skips valueless choices**; Java (`WdlTypeInference.java:47-50`) treats them as `String` and merges. | verified, B1 open item | — |
| Missing lint rules; model completeness; HTTP resolver ergonomics. | — | `p2_plan.md` Tasks 4–8 |
| **Loader bypasses the resolver for `file:` URLs** (`loader.rs:138-144` calls `std::fs::read_to_string` directly). | verified | — |
| **Scatter/conditional output rewrapping unimplemented.** Inside `scatter {}` a symbol is `T`, from the outer scope `Array[T]`; inside `if {}`, `T?`. Neither `infer_type` nor `scope_types` rewraps. Sole root cause of all 12 remaining `P1_INFERENCE_GAP` entries. **Java has the identical gap** — all 12 files fail Java's validator too — so closing it goes *beyond* parity. User deferred in B4. | verified in `B4_plan.md`, measured both sides | — |
| **Unresolvable call target.** Java registers an empty output set and errors on any member access (`WdlValidator.java:870-871`); Rust registers nothing and silently skips (`validators/mod.rs:2302-2305`). | verified in `B4_plan.md` §Finding 8 | — |
| **Call name bound as `Object` in `scope_types`** (`validators/mod.rs:2308-2311`) — same class of mistake B4 fixed for scatter bindings, currently latent. | verified in `B4_plan.md` §Finding 8 | — |
| **Rust permits struct literals to omit optional members; Java demands key-set equality.** Intentional divergence — Java is wrong (rejects the normative `test_struct.wdl`). Verdict should be `intentional`, not `divergent`. Neither side enforces the *required*-member rule. | verified in B4; written up in `java/TODO.md` Part 2 | — |
| **Java-side defects found in B4**, all written up in `java/TODO.md` Part 2: spec examples are never validated (only parsed); optional-member omission rejected; `input {}` declarations never type-checked; `as_map` false positive on `serde_pair.wdl`. Rust is *stricter* than Java on each. | verified, reproduced | `java/TODO.md` |

### Explicitly *not* gaps

Record these so they are not re-raised:

- **Validator class structure.** Java has 7 validator classes; Rust folds the
  collaborators into one `ValidatorRunner` in `validators/mod.rs`. The public
  API surface matches (`WdlValidator` / `WdlStaticAnalysisValidator` /
  `WdlLintingValidator`). Structural difference, not a behavioural gap.
- **Test counts.** Java's 658 vs Rust's 192 is almost entirely Java's 536
  per-file spec cases against Rust's 9 aggregate ones. Excluding spec examples,
  the suites were at **exact numeric parity (122 v 122)** as of 2026-09-28;
  Rust has since pulled ahead. The real gap is granularity — Tasks D1 and D3 —
  not coverage.
- **Member-access enum choices unvalidated** (`Color.Purple` → `EvalValue::Unknown`,
  silently accepted). Pre-existing in **both** Java and Rust, so fixing it would
  be a parity *regression*. Pinned by `accepts_member_access_choice_reference`.

### Acceptance

- A divergence table covering every Java `model/**` source file.
- Each `divergent`/`missing` row has an effort estimate and a tier assignment.
- `p2_plan.md` Tasks 1–8 are either absorbed into the table or explicitly closed.

**Dependency:** B2 (the type-system tier must be settled before auditing it).

**Effort:** ~2 days for the audit itself. Fixes sized on completion.

---

# Execution order

Tasks within a stage are independent and can be parallelized. Stages are ordered
by dependency.

```
Stage 1  A1 (codegen)          ──┐
         E1 (JAVA_HOME)          │  unblocks trustworthy builds on both sides
                                 │
Stage 2  C2 (enum NAME=value)  ──┤  must precede B1
         C1 (optionality guard)  │  independent; triage-heavy, start early
         B3 (loader dead code)   │  trivial, no dependencies
                                 │
Stage 3  B1 (enum compat)      ──┤  depends on C2
         B2 (merge_types)        │  independent
                                 │
Stage 4  A2 (clippy green)     ──┤  depends on B1, B2, B3 clearing dead code
         B4 (optionality prop.)  │  depends on B2; split out of it
         F1 (Java parity audit)  │  depends on B2; see below
         D1 (spec_parse)         │  independent
         D2 (http feature)       │  independent
                                 │
Stage 5  A3 (CI)               ──┤  depends on A2 being green
         E2 (README)             │
         E3 (make format verb)   │  trivial; after the fmt backlog is cleared
         D3 (per-file spec)      │  lowest priority
```

**Rationale for the ordering:**

- **A1 first** because every downstream verification runs against a parser no build
  step validates. If the checked-in grammar snapshot has drifted, fixing it later
  means re-triaging every test result obtained before then.
- **C2 before B1** because B1's compatibility comparison operates on the field C2
  restructures.
- **C1 early** despite being Stage 2 — it is the most likely task to surface
  cascading spec-suite failures, and that triage should not land on the critical
  path at the end.
- **A2 last among Tier A** because six of its twelve findings are Tier B items;
  closing it earlier would require `#[allow]` attributes that Tier B then removes.

---

# Estimated effort

| Task | Effort |
|---|---:|
| A1 — ANTLR codegen | 0.5 d + grammar-diff review |
| A2 — clippy green | 0.5 d |
| A3 — CI | 0.5 d |
| B1 — enum cross-import compat | 1 d |
| B2 — `merge_types` + literal inference | 1 d |
| B3 — loader dead code | 0.25 d |
| B4 — optionality propagation | 1 d + triage — **done**; premise void, re-scoped |
| C1 — optionality guard | 0.5 d + 1 d triage |
| C2 — enum choice names | 0.5 d |
| D1 — `spec_parse_test` + import maps | 1 d |
| D2 — HTTP feature in CI | 0.25 d |
| D3 — per-file spec granularity | 1 d |
| E1 — `JAVA_HOME` | 0.25 d |
| E2 — README / parity docs | 0.5 d |
| E3 — `make format` verb parity | 0.1 d |
| F1 — full Java↔Rust parity audit | 2 d (audit only; fixes sized after) |
| **Total** | **~11.85 days** |

Excludes the reserved-keyword spec ruling (Task A1 follow-up), which is a
cross-language decision, not engineering time.

---

# Relationship to existing plans

| This plan | Existing plan | Status change |
|---|---|---|
| B1 | `p0_plan.md` Task 2.2 | Re-scoped: not "partial" — the code is **dead**. Blocked on C2. |
| B2 | `p1_plan.md` Tasks 1.5 + 1.6 | Re-scoped: `merge_types` is **orphaned**, not merely wrong. Merged into one task; resolves 1.6's open question. **Done 2026-09-30.** |
| B4 | — | **New.** Split out of B2's "Inherited from C1" subsection, which was a separate concern. |
| C1, C2 | — | **New.** Neither appears in P0/P1/P2. |
| A1 | `rust_parser_fix_plan.md` §0.4 | Known since Phase 0, still unfixed. Promoted to highest priority. |
| A2, A3, E1 | — | **New.** Only discoverable by running the build. |
| D1 | `p2_plan.md` Task 8.2 | Expanded — `p2` covers the import-map assertion but not parse success/failure assertions. |
| D3 | `p2_plan.md` Task 8.1 | Unchanged, deprioritized. |
| E2 | `p2_plan.md` Task 9 | Merged `PARITY.md` into the README. |
| F1 | `p2_plan.md` Tasks 1–8 | **New umbrella.** Supersedes the ad-hoc P2 task list with a systematic audit. |

### Confirmed complete since those plans were written

- `p0_plan.md` Task 1 (all 5 subtasks) — baseline assignability checks now run at
  `ValidatorMode::Base`. Verified at `validate_bound_declaration:1860–1917` and
  `process_workflow_call:1927–2026`, with Java line references in the comments.
- `phase4_java_parity_audit.md` follow-up item 3 — `spec_validation_test.rs` now
  runs 6 tests including `all_v1_N_fail_examples_rejected_by_base_validator`.
- `p2_plan.md` Task 8.4 (partial) — `rust/wdl_tests/` deleted. **`rust/spec_examples/`
  (1,583 files) still present and still referenced by nothing.**

### Still unstarted and NOT promoted by this plan

`p1_plan.md` Tasks 2–6 and `p2_plan.md` Tasks 1–7 remain open. Notably
`p2_plan.md` Task 1 (`WdlSourceRange`) and Task 2 (`WdlWorkflowDag`) are the two
largest remaining feature gaps — the entire Java `dag/` package (424 LOC) has no
Rust counterpart, and `grep source_range rust/src` returns zero hits. They are
deferred here only because they are *additive*: they block downstream tooling but
do not cause the validator to return wrong answers. Schedule them immediately
after this plan.

---

# Verification

After each stage:

```bash
cd rust && cargo test && cargo clippy --all-targets -- -D warnings
```

After all stages:

```bash
# Rust — full, including feature-gated tests
cd rust && cargo test --all-features
cd rust && cargo clippy --all-targets -- -D warnings
cargo build 2>&1 | grep -q "ANTLR4 codegen failed" && echo "A1 REGRESSED"

# Java — pinned JDK
cd java && mvn -B test
```

**Cross-language check.** Compare diagnostic codes and severities across the shared
`wdl_tests/` fixture set (1:1 across all 14 subdirectories) and the spec-example
corpus. Expected end state:

- Non-spec test counts stay at parity (currently 122 each).
- Spec-example results agree file-for-file, with the sole documented exception of
  the reserved-keyword divergence — pending the Task A1 follow-up ruling.

---

# Out of scope

- `WdlSourceRange` and `WdlWorkflowDag` (`p2_plan.md` Tasks 1–2) — next plan.
- `throw_on_warnings` default alignment (Java defaults `true` for all three
  validators; Rust defaults `false` for base/static).
- Validator tiering philosophy — type-assignability and member-reference checks are
  base-tier in Java, static-tier in Rust. Documented at
  `tests/type_assignability_matrix_test.rs:1–11`. Needs a design decision, not a
  patch.
- Processor `super.`-delegation ergonomics (extracting default traversal bodies
  into free functions so `appending.rs` stops duplicating the element `match`).
- Performance work beyond the measurement enabled by Task D3.

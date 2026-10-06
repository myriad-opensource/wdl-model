# A1 — Fix ANTLR4 codegen and eliminate grammar drift (Rust)

**Status:** COMPLETE - all steps landed, 133/133 tests pass, codegen runs on every build
**Scope:** `rust/` only. No changes to `java/`, `python/`, `typescript/`, `go/`,
`wdl-grammar/`, or root build files.
**Supersedes:** task A1 as sketched in `updated_plan_20260928.md`, which assumed
the fix was confined to `build.rs`. Investigation showed it is not.

---

## 1. What is actually broken

### 1.1 The proximate bug (codegen never runs)

`build.rs:95–108` passes **both** `.g4` files to a **single** `java -jar`
invocation with `-lib antlr4/v1`:

```
java -jar antlr4-rust-tool.jar -Dlanguage=Rust -visitor -listener \
  -lib antlr4/v1 -o <scratch> antlr4/v1/WdlV1Lexer.g4 antlr4/v1/WdlV1Parser.g4
```

`WdlV1Parser.g4:3` declares `options { tokenVocab=WdlV1Lexer; }`, which requires
`WdlV1Lexer.tokens`. That file is produced *by the lexer pass* and written to
`-o`, never to `-lib`. ANTLR resolves `tokenVocab` before generating the lexer,
so it fails:

```
error(114): WdlV1Parser.g4:3:23: cannot find tokens file antlr4/v1/WdlV1Lexer.tokens
warning(125): implicit definition of token KEYWORD_VERSION in parser   (~40x)
```

**The tool exits 0 regardless.** `build.rs:112–117` only checks exit status, so
every build silently falls back to the checked-in files and prints:

```
warning: wdl-model@0.0.1: ANTLR4 codegen failed; falling back to pre-generated grammar files
```

A two-pass invocation was verified to work (see §3.1).

### 1.2 The real damage (the checked-in parser is stale)

Because codegen has never run, `rust/src/grammar/` is frozen at a grammar
revision that predates upstream `wdl-grammar` commit `9622412`:

> "Clay McLeod on the OpenWDL chat called out the associativity problem with
> expressions and that we were allowing keywords as identifiers. This corrects
> both of those."

The submodule is pinned at `27defc2` (`origin/main`), which **includes** that
commit. `rust/antlr4` is a symlink to `../wdl-grammar/antlr4`, so grammar
*source* drift is impossible — only the generated output is stale.

Two behavioral consequences:

**(a) Expression associativity.** Six rules changed from right-recursive to a
repetition loop:

```diff
 additiveExpression
-    : multiplicativeExpression (PLUS | MINUS) additiveExpression #additiveExprOperation
-    | multiplicativeExpression                                   #additiveExprNone
+    : multiplicativeExpression ((PLUS | MINUS) multiplicativeExpression)* #additiveExprOperation
```

Affected: `logicalOrExpression`, `logicalAndExpression`, `equalityExpression`,
`comparisonExpression`, `additiveExpression`, `multiplicativeExpression`.
**Not** affected: `powerExpression`, `unaryExpression`, `postfixExpression`
(verified against `antlr4/v1/WdlV1Parser.g4:471–486`).

`src/loader.rs:386–440` contains `combine_left_associative`, a ~55-line helper
written solely to re-associate the old right-recursive tree. It becomes dead
code under the new grammar.

**(b) Reserved keywords.** `strictIdentifier : anyIdentBase` became
`strictIdentifier : IDENTIFIER`, and the 40-alternative `anyIdentBase` rule was
deleted. Java (which regenerates every build) has always rejected keywords as
identifiers; Rust accepts them only because of the stale parser.

The comment at `tests/loader_test.rs:274–281` asserts this is an *intentional*
divergence and cites `anyIdentBase` in `wdl-grammar/antlr4/v1/WdlV1Parser.g4`.
That rule no longer exists. The comment is factually wrong and must go.

### 1.3 Why this cannot be a silent change

Regenerating is a **hard compile break**, which is good — the drift cannot slip
through. The new generated accessors are indexed:

```rust
fn PLUS(&self, i: usize) -> Option<Rc<TerminalNode<..>>>  // was: fn PLUS(&self) -> Option<..>
fn PLUS_all(&self) -> Vec<Rc<TerminalNode<..>>>
```

`loader.rs` calls `ctx.PLUS()`, `ctx.EQUAL()`, `ctx.ASTERISK()` etc. with no
argument → compile error. Additionally, because `(...)* ` matches zero times,
`*ExprOperation` now fires for *every* expression including bare literals, so
the current unconditional `pop_expr(); pop_expr();` would underflow the stack.

---

## 2. Normative reference: what Java does

Per instruction, Java is authoritative. The relevant code is already written and
tested there.

### 2.1 Helpers — `java/src/main/java/com/myriad/wdl/model/WdlV1Loader.java:511–538`

```java
private List<WdlExpression> popExpressionChain(int expressionCount) {
  // pop `expressionCount` expressions, then reverse into left-to-right order
}

private List<String> collectBinaryOperatorSymbols(ParserRuleContext ctx) {
  List<String> operators = new ArrayList<>();
  for (int i = 1; i < ctx.getChildCount(); i += 2) {   // odd children are operators
    operators.add(ctx.getChild(i).getText());
  }
  return operators;
}

private WdlExpression foldBinaryOperations(
    List<WdlExpression> expressions, List<WdlBinaryOperation.Operator> operators) {
  WdlExpression folded = expressions.get(0);
  for (int i = 0; i < operators.size(); i++) {
    folded = new WdlBinaryOperation(folded, operators.get(i), expressions.get(i + 1));
  }
  return folded;                                        // strict left fold
}
```

### 2.2 Visitor shape — `WdlV1Loader.java:1899–2032`

Uniform-operator rules (`||`, `&&`) count tokens directly:

```java
int operatorCount = ctx.LOGICAL_OR().size();
if (operatorCount == 0) return null;                    // passthrough: operand stays on stack
List<WdlExpression> expressions = popExpressionChain(operatorCount + 1);
// build `operatorCount` copies of OR
stack.push(foldBinaryOperations(expressions, operators));
```

Mixed-operator rules (`==`/`!=`, `<`/`<=`/`>`/`>=`, `+`/`-`, `*`/`/`/`%`) use
`collectBinaryOperatorSymbols` and switch on the symbol text, throwing
`AssertionError` on an unknown symbol.

**The zero-operator early return is the critical detail.** It leaves the single
already-visited operand on the stack untouched, making the rule a transparent
passthrough — exactly replacing the deleted `#...ExprNone` alternatives.

### 2.3 Build model — `java/pom.xml:127–143`

Java checks in **no** generated parser. `antlr4-maven-plugin` regenerates into
`target/generated-sources/antlr4/` on every build. The grammar is wired in as
per-file symlinks:

```
java/src/main/antlr4/com/myriad/wdl/model/v1/grammar/WdlV1Lexer.g4
    -> ../../../../../../../../../../wdl-grammar/antlr4/v1/WdlV1Lexer.g4
```

Drift is structurally impossible because there is nothing to drift.

### 2.4 Tests — `java/src/test/java/org/openwdl/wdl/model/WdlV1LoaderGrammarBehaviorTest.java:71–97`

```java
@Test void rejectsReservedKeywordAsDeclarationIdentifierTask() {
  Path fixture = FIXTURES_ROOT.resolve("keyword_decl_identifier_task.wdl");
  assertThrows(WdlException.class, () -> WdlV1Loader.load(fixture.toFile()));
}
// ...AsDeclarationIdentifierIf, ...AsTaskInputIdentifier, ...AsMetadataKey
```

Fixtures live at repo-root `wdl_tests/grammar_behavior/` and are **shared** with
the Rust suite (`tests/loader_test.rs:18–23, 213–215`). No fixture changes needed.

Java also has three left-associativity tests over
`associativity_{additive,multiplicative,logical_or}_chain.wdl`
(`WdlV1LoaderGrammarBehaviorTest.java:~20–69`) which Rust already mirrors.

---

## 3. Design decisions

### 3.1 Codegen: two sequential passes

Verified working by hand:

```
# Pass 1 — lexer; emits WdlV1Lexer.tokens into <out>
java -jar antlr4-rust-tool.jar -Dlanguage=Rust -visitor -listener \
  -o <out> antlr4/v1/WdlV1Lexer.g4

# Pass 2 — parser; -lib points at the tokens produced by pass 1
java -jar antlr4-rust-tool.jar -Dlanguage=Rust -visitor -listener \
  -lib <out>/antlr4/v1 -o <out> antlr4/v1/WdlV1Parser.g4
```

Pass 2 runs clean — no `error(114)`, no `warning(125)`.

Note the tool **mirrors the input path under `-o`** (output lands in
`<out>/antlr4/v1/`), which is why `build.rs`'s recursive `find_file` helper
(L20–33) exists. Keep it; locate `WdlV1Lexer.tokens` with it and derive pass 2's
`-lib` from its parent directory rather than hardcoding.

### 3.2 Staleness prevention — recommended: generate into `OUT_DIR` only

To mirror Java (§2.3) and make drift *structurally* impossible rather than
merely detectable:

- `build.rs` generates into `$OUT_DIR` on every build.
- **Delete** all 10 generated artifacts from `src/grammar/` and from git.
  Confirmed safe: nothing outside `src/grammar/` reads `.tokens` or `.interp`
  at runtime (they are pure ANTLR build artifacts).
- `src/grammar/mod.rs` is hand-written and stays tracked; it pulls the generated
  modules in from `OUT_DIR`.
- Missing JRE or missing JAR becomes a **hard build failure**, matching Maven.
  `antlr4-rust-tool.jar` is vendored in-tree and tracked (2.1 MB), so the only
  external requirement is a JRE — no network access needed.

**Implementation detail.** The generated files begin with inner attributes
(`#![allow(dead_code)]` etc.), which `include!` does not permit. The standard
workaround: have `build.rs` emit `$OUT_DIR/grammar_modules.rs` containing
absolute-path module declarations —

```rust
#[allow(clippy::all)]
#[path = "/abs/path/to/out_dir/wdlv1lexer.rs"]
pub mod wdlv1lexer;
// ... 5 more
```

— and have `src/grammar/mod.rs` do
`include!(concat!(env!("OUT_DIR"), "/grammar_modules.rs"));`.
`#[path]` loads each file as a real module file, where inner attributes are
legal. Module paths stay `crate::grammar::wdlv1parser`, so the generated
`use super::wdlv1parserlistener::*;` cross-references keep resolving unchanged.

**Fallback (3.2b)** if the `#[path]` shim misbehaves: keep the six `.rs` files
tracked in `src/grammar/`, but have `build.rs` regenerate and overwrite them on
*every* build, copying all 10 artifacts (including `.tokens`/`.interp`, which
`GENERATED_FILES` currently omits — the reason they are stale today), and
hard-fail on any codegen error. Drift then shows up as a dirty worktree instead
of being impossible. This is weaker; use only if 3.2 proves unworkable. **Step 2
is a go/no-go gate on this choice** — I will report which path is taken before
proceeding.

### 3.3 Error handling

All three current soft-skip paths become hard errors (`panic!`):

| `build.rs` site | Today | After |
|---|---|---|
| L55–58 JAR absent | warn + fallback | `panic!` |
| L62–68 submodule absent | warn + fallback | `panic!` with `git submodule update --init` hint |
| L72–80 Java absent | warn + fallback | `panic!` |
| L112–117 non-zero exit | warn + fallback | `panic!` (per pass) |
| L124–135 missing output | warn + fallback | `panic!` — this is the real signal, since the tool exits 0 on `error(114)` |

The `GENERATED_FILES` completeness check stays; it is the only reliable
detector of a partially-failed run.

### 3.4 Preserved behavior

The `WdlV1ParserParserContext` → `WdlV1ParserContext` post-processing
(`build.rs:147–153`) is still required and must be retained, applied to the
generated `wdlv1parser.rs` in `OUT_DIR`.

### 3.5 Reserved keywords — adopt upstream/Java behavior

Accept the stricter grammar. Rust will reject reserved keywords as identifiers,
matching Java. This is a **behavioral tightening**: WDL that uses e.g. `in` as a
variable name will stop parsing in Rust. That is upstream's deliberate decision
(`9622412`) and the whole point of parity.

---

## 4. Work plan

Ordered; each step ends in a verifiable state.

**Step 1 — `build.rs` two-pass codegen.**
Split L95–108 into two invocations per §3.1. Locate `WdlV1Lexer.tokens` via
`find_file`; pass its parent as `-lib` for pass 2. Convert soft skips to hard
errors per §3.3. Keep `find_file` and the `WdlV1ParserParserContext` rewrite.

**Step 2 — wire up `OUT_DIR` modules (go/no-go gate for §3.2).**
Emit `$OUT_DIR/grammar_modules.rs`; rewrite `src/grammar/mod.rs` to `include!`
it, preserving the existing `#![allow(unused_parens)]` and per-module
`#[allow(clippy::all)]`. Delete the 10 generated artifacts from `src/grammar/`.
Update `src/grammar/mod.rs`'s doc comment (it currently says "run `cargo build`
to regenerate", which stays true).
*Gate:* if `cargo build --offline` cannot be made to work here, stop and switch
to §3.2b before continuing. **Report either way.**

**Step 3 — rewrite the six visitor methods** (`src/loader.rs:2790–2887`).
Port §2.1/§2.2 idiomatically:
- Add `pop_expression_chain(n) -> Vec<WdlExpression>` (pop n, reverse).
- Add `collect_binary_operator_symbols(ctx) -> Vec<String>` (odd-index children).
- Add `fold_binary_operations(exprs, ops) -> WdlExpression` (left fold).
- Each `visit_*ExprOperation`: `visit_children`, count operators, **return early
  without pushing if zero**, else pop `n+1`, map symbols to `BinaryOperator`,
  fold, push.
- Unknown operator symbol → `panic!`, mirroring Java's `AssertionError` and the
  existing `panic!`s at L2838/L2878.

Use `ctx.LOGICAL_OR_all().len()` / `ctx.LOGICAL_AND_all().len()` for the two
uniform rules, matching Java's `ctx.LOGICAL_OR().size()`.

**Step 4 — delete `combine_left_associative`** (`src/loader.rs:386–440`),
including its now-obsolete doc comment describing right-recursion. Leave
`visit_powerExprOperation` and `visit_unaryExprOperation` untouched (§1.2a).

**Step 5 — invert the four keyword tests** (`tests/loader_test.rs:274–305`).
Rename `accepts_reserved_keyword_as_*` → `rejects_reserved_keyword_as_*`,
assert `load_from_path(...).is_err()`, and replace the incorrect comment block
at L274–281 with one that states the grammar reserves these keywords and
references `WdlV1LoaderGrammarBehaviorTest`. Fixtures are shared and unchanged.

**Step 6 — validate** (§5).

**Step 7 — cleanup.** Remove `target/a1-baseline/`, `target/a1-scratch/`,
`target/a1-norm/`. Confirm `git status --short` shows only intended changes.

---

## 5. Validation

| Check | Expected |
|---|---|
| `cargo build --offline` | succeeds, **no** `ANTLR4 codegen` warning |
| `cargo test --offline` | baseline is **133/133**; triage every delta individually |
| Associativity tests (`expression_operator_semantics`, 7 tests) | still pass — they encode the left-assoc behavior the old workaround faked and the new grammar produces natively |
| 4 inverted keyword tests | pass as `rejects_*` |
| `spec_parse_test` (~493 spec files) | watch closely — any WDL using a reserved keyword as an identifier now fails; this is expected under §3.5 but each case must be eyeballed |
| Negative test: corrupt a `.g4` | build **fails** (today: warns and silently falls back) |
| Negative test: `PATH` without `java` | build **fails** with a clear message |

Deliberately **not** run: `cargo clippy` cleanliness (task A2 — already 12
pre-existing errors) and `--features http-resolver` (cannot build offline; needs
crates.io).

---

## 6. Risks

1. **`spec_parse_test` fallout.** Highest-likelihood surprise. If spec fixtures
   use reserved keywords as identifiers, they will now fail to parse. Per §3.5
   that is correct-by-Java, but if the count is large it may indicate the spec
   corpus disagrees with the grammar — I will stop and report rather than mass-edit
   fixtures.
2. **Hard build dependency on a JRE.** Anyone building the Rust crate now needs
   Java, matching Java/Maven. Worth noting: this would break a hypothetical
   docs.rs publish. Flagging, not solving.
3. **`#[path]`/`include!` shim** — mitigated by the Step 2 gate and §3.2b fallback.
4. **Operator-symbol extraction.** Java's odd-index child walk assumes a flat
   `expr op expr op expr` child list. Valid for these six rules, but the Rust
   port must be checked against the regenerated contexts rather than assumed.

---

## 7. Out of scope

- A2 (clippy), B1–B3, C1, C2, D1–D3, E1–E2 from `updated_plan_20260928.md`.
- The `JAVA_HOME` mismatch (Task E1). Maven needs an explicit override here;
  `build.rs` invokes bare `java` and is unaffected.
- Any change to `wdl-grammar/`, or to the shared `wdl_tests/` fixtures.

---

## 8. Outcome

All seven steps landed. Design 3.2 (generate into `OUT_DIR`, nothing checked
in) was adopted - the Step 2 gate passed on the first build, so the 3.2b
fallback was not needed.

**Result: 133/133 tests pass**, unchanged from baseline, with zero `ANTLR4
codegen` warnings. The parser is now regenerated from `wdl-grammar` on every
build.

### Predictions that held

- Exactly **9** compile errors from the indexed-accessor change, at the
  predicted `loader.rs` sites.
- Exactly **4** keyword-test failures, no others.
- The 7 `expression_operator_semantics` associativity tests passed *without
  modification* both before and after, confirming the Java-style left fold
  reproduces what `combine_left_associative` was faking.

### The one surprise: spec-example parse failures

Three v1.2 and four v1.3 spec examples stopped parsing (`String in`, `version`
as a metadata key, `task.description`, `task.previous`). Per Risk 1 this was
escalated rather than patched around - and the check vindicated the approach:
**Java already carries a byte-identical allowlist** for exactly these files:

- `WdlV12SpecExamplesTest.java:43` - `parseFailuresExpectedWithReservedKeywordsV1_2`
  = `test_find_task.wdl`, `test_meta_values.wdl`, `test_runtime_info_task.wdl`
- `WdlV13SpecExamplesTest.java:43` - same three plus `test_task_previous.wdl`

Rust was mirrored with `RESERVED_KEYWORD_PARSE_FAILURE` in
`tests/spec_validation_test.rs`. These spec examples are simply invalid under
the current grammar; both implementations now agree on that.

### Unplanned finding: a 25-50x speedup

`spec_parse_test` went 37.2s -> 1.4s and `spec_validation_test` 33.0s -> 0.8s.
Verified as genuine, not silent mass failure: `spec_validation_test` asserts
parse *and* validate success across all 441 non-`_fail` spec files and passes
fully. The old cost was the right-recursive grammar's deep nesting combined
with `combine_left_associative`'s O(n^2) recursive spine rebuild; the new
`(op operand)*` loop folds in linear time.

### Verified failure modes

| Scenario | Before | After |
|---|---|---|
| JAR missing | warn + silent fallback | `panic!` at `build.rs:92` |
| Grammar submodule missing | warn + silent fallback | `panic!` at `build.rs:99` with submodule-init hint |

Corrupting a `.g4` was *not* exercised directly, as that would dirty the
`wdl-grammar` submodule, which is out of scope. The submodule was confirmed
clean at `27defc2` after all work.

### Follow-ups this exposed

1. **Hard JRE dependency.** Building the Rust crate now requires Java, matching
   Maven. Would block a docs.rs publish. Flagged, not solved.
2. **`tests/spec_parse_test.rs` is near-worthless** - `let _ = load_from_path(path)`
   asserts only "does not panic", so all 493 files could fail to parse and it
   would still pass. It provided no signal here; `spec_validation_test` caught
   everything. This strengthens the case for task **D1**.
3. **`StackItem::{ImportStandard, ImportStar, ImportMembers, StructMember}`**
   still warn as never-constructed (task **B3**, untouched).

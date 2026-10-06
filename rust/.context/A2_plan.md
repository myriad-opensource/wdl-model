# A2 — Make the Rust lint gate pass

**Status:** COMPLETE — lint gate green, 133/133 tests pass. The one deferred
acceptance item (`cargo fmt --check`, failing for pre-existing reasons) was
resolved in a separate follow-up commit; see §8 Follow-up 1.
**Scope:** `rust/` only.
**Baseline (re-measured after A1 landed):**
`cargo clippy --offline --all-targets -- -D warnings` fails with **14 lints** —
12 in the library plus 2 deny-by-default errors in an integration test.

---

## 1. Why this matters

`rust/Makefile:11–12` defines the gate:

```make
lint:
	@cargo clippy -- -D warnings
```

Root `Makefile:40–41` wires it in via `lint-rust`. It has never been green, so
it catches nothing. A1 already demonstrated the cost of an advisory-only signal
(a `cargo:warning` nobody acted on froze the parser for months).

Note the gate has a **second** hole independent of the lint failures: it omits
`--all-targets`, so it never lints `tests/`, and the two deny-by-default
`approx_constant` errors there are invisible to `make lint`. See Q2.

---

## 2. Complete inventory

Re-measured; matches `updated_plan_20260928.md`'s A2 evidence exactly. A1 did
not add or remove any lint.

### Tier 1 — mechanical, no design questions (8 lints)

| # | Lint | Site | Clippy's exact suggestion |
|---|---|---|---|
| 1 | `approx_constant` (**deny-by-default**) | `tests/processor_test.rs:247:59` | — |
| 2 | `approx_constant` (**deny-by-default**) | `tests/processor_test.rs:336:71` | — |
| 3 | `needless_splitn` | `src/validators/mod.rs:1947:32` | `.split('.')` |
| 4 | `needless_splitn` | `src/validators/mod.rs:1996:26` | `i.key.split('.')` |
| 5 | `while_let_loop` | `src/loader.rs:869:9` | `while let Some(StackItem::Expr(_)) \| Some(StackItem::StringLiteral(_)) = self.stack.last() { .. }` |
| 6 | `nonminimal_bool` | `src/validators/mod.rs:1365:20` | `!(l_str \|\| r_str \|\| l_num && r_num)` |
| 7 | `redundant_closure` | `src/validators/mod.rs:1600:18` | `type_to_wdl` |
| 8 | `should_implement_trait` | `src/version.rs:37:5` | "implement `std::str::FromStr` or choose a less ambiguous name" |

Plus one non-lint diagnostic:

| # | Issue | Site |
|---|---|---|
| 9 | `warning: unused manifest key: toolchain` | `rust/Cargo.toml:27–29` |

### Tier 2 — dead code (6 lints) — **blocks completion, see Q1**

| Lint | Site | Owning task |
|---|---|---|
| `StackItem::{ImportStandard, ImportStar, ImportMembers, StructMember}` never constructed | `src/loader.rs:329–335` | B3 |
| method `find_enum_idx` never used | `src/loader.rs:935` | B3 |
| method `is_compatible_with` never used (`StructShape`) | `src/validators/mod.rs:74` | B1 |
| field `value_type_wdl` never read (`EnumShape`) | `src/validators/mod.rs:82` | B1 |
| method `is_compatible_with` never used (`EnumShape`) | `src/validators/mod.rs:87` | B1 |
| method `merge_types` never used | `src/validators/mod.rs:359` | B2 |

---

## 3. Tier 1 fix detail

### 3.1 `approx_constant` — two different situations, two different fixes

**`tests/processor_test.rs:247`** is a float *rendering* assertion:

```rust
assert_eq!(expression_to_wdl(&WdlExpression::FloatLit(3.14)), "3.14");
```

`3.14` is arbitrary sample data; nothing about π is intended. Change the
literal and the expected string together (e.g. `2.5` / `"2.5"`). Intent
preserved.

**`tests/processor_test.rs:336`** is different — the enum choice is *named* `PI`:

```rust
en.elements.push(WdlEnumChoice::with_value("PI", WdlExpression::FloatLit(3.14)));
```

The assertion two lines later only checks that `infer_enum_value_type` returns
a type, so the value is irrelevant to the test. Blanking it to `2.5` would make
the name `PI` nonsense. Use `std::f64::consts::PI` instead — that is precisely
what the lint is asking for, and it keeps the fixture self-consistent.

### 3.2 `needless_splitn` ×2

Both extract a call-input root key before the first `.`:

```rust
input.key.splitn(2, '.').next()   →   input.key.split('.').next()
```

`.next()` on the first element is identical either way. Pure simplification.

### 3.3 `while_let_loop`

`src/loader.rs:867–878`, `drain_while_expr`. Apply clippy's suggestion
verbatim; the or-pattern is preserved and the `_ => break` arm becomes the
`while let` failure case.

### 3.4 `nonminimal_bool`

Current (`validators/mod.rs:1365`):

```rust
if !(l_num && r_num) && !(l_str || r_str) {
```

Clippy suggests `!(l_str || r_str || l_num && r_num)`. Verified equivalent
(both reduce to `!(A&&B) && !C && !D`), but the suggestion leans on `&&`
binding tighter than `||` and reads worse than the original. Proposal —
introduce named bindings, which is clippy-clean *and* clearer:

```rust
let numeric_pair = l_num && r_num;
let string_operand = l_str || r_str;
if !(numeric_pair || string_operand) {
```

This preserves the rule being expressed: `+` needs either two numerics or at
least one string.

### 3.5 `redundant_closure`

`.map(|t| type_to_wdl(t))` → `.map(type_to_wdl)` at `validators/mod.rs:1600`.

⚠️ **Adjacency warning:** this is 2 lines above `validators/mod.rs:1602–1613`,
the `EnumShape.choices` construction that **task C2 rewrites**. If C2 lands
first this hunk may move. Low risk, but the two tasks touch neighbouring lines —
worth sequencing deliberately rather than in parallel.

### 3.6 `should_implement_trait` — follow Java

`src/version.rs:37` defines an inherent `from_str` returning `Option<Self>`,
which shadows `std::str::FromStr::from_str`.

Java's counterpart (`java/src/main/java/com/myriad/wdl/model/WdlVersion.java:30`):

```java
/** Converts a source-level version string such as {@code 1.3} into the matching enum. */
public static WdlVersion fromString(String versionString) {
  return Arrays.stream(WdlVersion.values())
      .filter(v -> v.versionString.equals(versionString))
      .findFirst()
      .orElse(null);           // null on unknown == Option::None
}
```

Java uses a plain static named `fromString` returning null on miss, and does
**not** implement any standard parse interface. Per the follow-Java rule, the
matching move is a **rename keeping the `Option<Self>` return** rather than
implementing `FromStr`.

This is also the better Rust answer: implementing `FromStr` would force the
return type to `Result<Self, E>` and require inventing an error type for a
function whose only caller immediately pattern-matches on `Option`.

Blast radius is **one call site**: `src/loader.rs:1117`. No test references it.
The existing doc comment already mirrors Java's wording and can stay.

**Exact name is still open - see Q4**, which lays out the three candidates and
why I favour `from_version_string`.

### 3.7 `unused manifest key: toolchain`

`rust/Cargo.toml:27–29`:

```toml
[toolchain]
channel = "1.95.0"
components = ["rust-src"]
```

This is `rust-toolchain.toml` syntax placed in `Cargo.toml`, where Cargo
ignores it. It has therefore never pinned anything. See Q3 — this needs a
decision, not just a mechanical fix.

---

## 4. Tier 2 — the dead code problem

`updated_plan_20260928.md` is explicit:

> **Dead code** — **do not silence these here.** They are Tier B. Task A2 is
> complete only after B1–B3 land.
>
> **Acceptance:** `cargo clippy --all-targets -- -D warnings` exits 0.
> No new `#[allow(dead_code)]` or `#[allow(clippy::...)]` attributes were added.

These two clauses **cannot both be satisfied** by A2 alone. The dead code is
dead because the corresponding checks are unimplemented:

- `EnumShape::is_compatible_with` / `value_type_wdl` — cross-import enum
  compatibility is collected into `enum_shapes` and then never compared (B1).
- `StructShape::is_compatible_with` — the equivalent check *is* performed, but
  is **inlined** at `validators/mod.rs:1571` (`existing_wdl != shape.ordered_member_type_wdl`)
  rather than calling the method. Not a drop-in: the inlined comparison builds a
  bare `IndexMap`, not a `StructShape`.
- `merge_types` (`validators/mod.rs:359`) — **orphaned**; no type widening
  happens anywhere (B2).
- `StackItem` import variants + `find_enum_idx` — unreachable loader paths (B3).

Also relevant: Java has **no** `StructShape`/`EnumShape`/`isCompatibleWith`
equivalent at all (grep across `java/src/main` returns nothing). So this
scaffolding is not mirroring a Java design — it is Rust-only speculative
structure. That weakens the case for preserving it untouched and is worth
weighing in Q1.

---

## 5. Proposed work plan (pending Q1–Q4)

**Step 1 — Tier 1 library lints.** Items 3–8: `needless_splitn` ×2,
`while_let_loop`, `nonminimal_bool`, `redundant_closure`, `from_str` rename
(+ update `loader.rs:1117`).

**Step 2 — Tier 1 test lints.** Items 1–2, `approx_constant`.

**Step 3 — manifest.** Item 9, per Q3.

**Step 4 — gate widening.** Per **decision Q2**: change `rust/Makefile:11–12`
from `cargo clippy -- -D warnings` to
`cargo clippy --all-targets -- -D warnings`, so the gate covers `tests/` and
not just the library. Expect this to surface lints in test code that has never
been linted; the two known `approx_constant` errors are already counted in §2,
but others may appear and will be fixed as part of this step.

**Step 5 — Tier 2 dead code.** Per **decision Q1**: annotate with
`#[allow(dead_code)]` plus a `TODO(B1)` / `TODO(B2)` / `TODO(B3)` comment
naming the task that will consume each item. This intentionally overrides the
"no new `#[allow]`" clause in `updated_plan_20260928.md`'s A2 acceptance
criteria; that clause is superseded here. Six annotations:

| Item | Site | Marker |
|---|---|---|
| `StackItem` import variants | `src/loader.rs:329–335` | `TODO(B3)` |
| `find_enum_idx` | `src/loader.rs:935` | `TODO(B3)` |
| `StructShape::is_compatible_with` | `src/validators/mod.rs:74` | `TODO(B1)` |
| `EnumShape::value_type_wdl` | `src/validators/mod.rs:82` | `TODO(B1)` |
| `EnumShape::is_compatible_with` | `src/validators/mod.rs:87` | `TODO(B1)` |
| `merge_types` | `src/validators/mod.rs:359` | `TODO(B2)` |

Scope each `#[allow]` as narrowly as the lint permits (on the specific item,
never on a module or the crate), so that unrelated dead code introduced later
still fails the gate.

**Step 6 — validate:**
- `cargo clippy --offline --all-targets -- -D warnings` exits 0
- `make lint` exits 0 (now equivalent, per Q2)
- `cargo test --offline --no-fail-fast` still **133/133**
- `cargo fmt --check` clean
- every new `#[allow]` carries a `TODO(Bn)` marker and sits on a single item

---

## 6. Risks

1. **C2 adjacency** (§3.5) — `redundant_closure` sits 2 lines from C2's rewrite
   target. Sequence, don't parallelise.
2. **`nonminimal_bool` is on a real type rule.** `validators/mod.rs:1365`
   governs `+` operand checking. The refactor is provably equivalent, but it is
   live validation logic, not cosmetics — the 133-test suite must stay green.
3. **Pinning the toolchain (Q3) changes every contributor's environment.**
   `1.95.0` is installed and active here, but `stable` is `1.98.0` and the two
   disagree on one lint - see Q3 for the measurement.
4. **Widening the gate (Q2) may surface unknown lints in test code**, which has
   never been linted. The two `approx_constant` errors are known; others are
   possible and would be fixed within A2.

---

## 7. Decisions and open questions

### Q1 - Tier 2 dead code - DECIDED: annotate with `#[allow(dead_code)]`

Option (d). Each site gets a narrowly-scoped `#[allow(dead_code)]` plus a
`TODO(Bn)` marker naming the task that will consume it, on the assumption the
code is genuinely wanted later. This **supersedes** the "no new `#[allow]`"
acceptance clause in `updated_plan_20260928.md`. Detail in section 5, Step 5.

### Q2 - Widen the lint gate - DECIDED: yes

`rust/Makefile` gains `--all-targets`. Detail in section 5, Step 4.

### Q3 - the `[toolchain]` key: three options, not two

My earlier framing was incomplete. There are **three** distinct mechanisms, and
they are not interchangeable.

**What exists today does nothing.** `rust/Cargo.toml:27-29` holds a
`[toolchain]` table. Cargo has no such key, ignores it, and emits
`warning: unused manifest key: toolchain`. Nothing is pinned. It looks like
`rust-toolchain.toml` content that landed in the wrong file.

**Option A - delete it.** Zero behavior change. The warning disappears. No
reproducibility guarantee.

**Option B - move it to `rust/rust-toolchain.toml`.** This is the only file
rustup honours. Anyone running `cargo` anywhere under `rust/` is *automatically
switched* to the named toolchain, downloading it if absent. Strong
reproducibility; hard requirement on rustup, plus network on first use.

**Option C - add `rust-version = "1.95.0"` to `[package]`.** This is a real
Cargo key (MSRV). It does not select a toolchain; it makes Cargo emit a clear
error if the *active* toolchain is older. Documents the floor without forcing a
ceiling.

B and C are **complementary**, not alternatives: B pins what the gate runs, C
documents what consumers need.

#### Why this matters here - measured, not theoretical

The active default toolchain is `1.95.0`, but `stable` on this machine is
`1.98.0`. The repo pins nothing, so which one you get depends purely on the
developer's rustup default. I ran the same clippy invocation under both:

| Toolchain | Library lints |
|---|---|
| 1.95.0 (active default) | **12** |
| 1.98.0 (`stable`) | **11** |

The difference is `clippy::nonminimal_bool` at `src/validators/mod.rs:1365`
(section 3.4) - it fires on 1.95 and **not** on 1.98. Verified by grepping both
outputs (`1` vs `0`).

So the lint set this task is chartered to fix is *itself* version-dependent. An
unpinned `-D warnings` gate is non-deterministic across contributors: someone
on 1.98 can commit code that a 1.95 CI rejects, and vice versa. That argues for
Option B on its own merits, independent of style preference.

#### On the `components = ["rust-src"]` line

Whether or not you pin, **`rust-src` appears unnecessary.** It is needed for
`-Z build-std` or for rust-analyzer to index the standard library. This crate
does neither: no `build-std`, no `no_std`, no `.cargo/config.toml`. It is a
per-developer editor convenience, not a project build requirement. I would drop
it and keep only `channel`, unless you know of a reason to keep it.

#### Recommendation

**B + C, dropping `rust-src`** - a new `rust/rust-toolchain.toml` containing
only a `[toolchain]` table with `channel = "1.95.0"`, plus
`rust-version = "1.95.0"` added to `[package]` in `rust/Cargo.toml`.

Rationale: pinning is already the house convention (`go/go.mod:3` pins
`go 1.26.5`; `java/pom.xml:55-57` pins compiler release 11 - `typescript/` and
`python/` pin nothing), and the measured 1.95-vs-1.98 divergence means an
unpinned clippy gate cannot be trusted.

**The tradeoff you would be accepting:** every contributor gets silently
switched to 1.95.0 inside `rust/`, and a first-time build on a machine without
it needs network access to fetch the toolchain. It also means deliberately
running one minor version behind `stable`, so you must bump the pin manually to
pick up new lints. If you would rather not impose that, **Option A + C** (delete
the table, keep the MSRV key) is the low-friction choice - you lose gate
determinism but keep the documentation value.

**Your call needed on:** B+C, A+C, or plain A. And confirm dropping `rust-src`.

**DECIDED: Option B.** Pin to `1.95.0` via a new `rust/rust-toolchain.toml`.
The `[toolchain]` table is removed from `rust/Cargo.toml`. `rust-src` is
dropped per the reasoning above (unused; no `build-std`, no `no_std`). Option C
(`rust-version` MSRV key) was **not** requested and is not being added - it
remains available as a later addition if desired.

### Q4 - `from_str`: what the options actually cost

**The lint.** `clippy::should_implement_trait` fires because an *inherent*
method named `from_str` shadows `std::str::FromStr::from_str`. Callers with the
trait in scope get ambiguity, and `"1.3".parse()` does not work. It is a naming
collision complaint, nothing more.

**Current signature** (`src/version.rs:37`): `pub fn from_str(s: &str) -> Option<Self>`

**The one caller** (`src/loader.rs:1115-1121`) is `visit_versionStatement`:
it does `if let Some(v) = WdlVersion::from_str(&text) { self.document.wdl_version = Some(v); }`.
An unrecognized version is **silently ignored** - no error, no diagnostic.

Java does the same thing (`WdlV1Loader.java:565-570`):
`doc.setWdlVersion(WdlVersion.fromString(version));` where `fromString` returns
`null` on a miss.

This is decisive for the trait question: **no caller wants an error value.**
`FromStr` would force `Result<Self, E>`, so I would have to invent an error type
that the sole caller immediately discards.

**Option A - implement `std::str::FromStr`.**
- Gains: `"1.3".parse::<WdlVersion>()`, generic-code interop.
- Costs: invent an `Err` type; convert Option to Result and back again at the
  only call site. No `FromStr` impl exists anywhere else in this crate, so it
  would be a lone exception. No Java counterpart.

**Option B - rename, keep `Option<Self>`.** Silences the lint, zero semantic
change, one call site to update.

If B, the name matters. Three candidates:

| Candidate | Argument |
|---|---|
| `from_string` | Literal transliteration of Java's `fromString`. Mildly misleading in Rust, where `from_string` implies taking an owned `String`, not `&str`. |
| `from_wdl_str` | Matches the crate's dominant convention - `to_wdl_str` appears 5x (`types/mod.rs:27`, `expressions/mod.rs:48/192/220/382`) and `from_wdl_str` already exists at `expressions/mod.rs:442`. But a version string is not really "WDL source text" the way an operator token is. |
| `from_version_string` | Exact inverse of the existing `version_string()` on the same type (`version.rs:26`), which itself already mirrors Java's `getVersionString()`. Self-documenting, no type confusion. |

**Recommendation: Option B with `from_version_string`.** Java pairs
`getVersionString()` with `fromString()`; Rust already has `version_string()`,
so `from_version_string()` completes the same pair while reading naturally in
Rust. One-line rename plus `loader.rs:1117`.

I am flagging rather than just doing this because `updated_plan_20260928.md`
listed implementing the trait as "preferred" - the evidence above (no error
consumer, no sibling `FromStr` impls, no Java analogue) is why I think that call
should be reversed.

**Your call needed on:** Option A vs B, and if B, which of the three names.

**DECIDED: Option B, named `from_version_string`.** Keeps `Option<Self>`;
no `FromStr` impl. One call site to update (`src/loader.rs:1117`).

---

## 8. Outcome

All six steps landed. **Result: 133/133 tests pass**, unchanged from baseline,
and `make lint` now passes with the widened `--all-targets` gate.

### Validation run

| Gate | Command | Result |
|---|---|---|
| Build | `cargo build --offline` | pass |
| Lint | `cargo clippy --offline --all-targets -- -D warnings` | pass |
| Lint (make) | `make lint` | pass |
| Tests | `cargo test --offline --no-fail-fast` | **133 passed, 0 failed** |
| Format | `cargo fmt --check` | **FAIL - pre-existing; resolved post-A2, see Follow-up 1** |
| Submodule | `git submodule status` | clean at `27defc2` |

The clippy run was repeated cold under a scratch `CARGO_TARGET_DIR` to rule out
a stale fingerprint masking lints. Test-target artifacts
(`loader_test-*.d`, `processor_test-*.d`, `spec_validation_test-*.d`,
`validator_test-*.d`) were confirmed present, proving `--all-targets` really did
lint `tests/` and not just the library.

### Predictions that held

- All 14 lints (8 Tier 1 + 6 Tier 2) cleared; the gate is green.
- Risk 2 held: the `nonminimal_bool` refactor at `validators/mod.rs:1376` is on
  live `+`-operand type logic, and the suite stayed green.
- Risk 3 held: pinning to `1.95.0` is a local no-op but re-enables
  `nonminimal_bool`, which is exactly why Step 1's fix was required.

### Prediction that did not hold: Risk 4

Widening to `--all-targets` surfaced **no** new test-code lints beyond the two
known `approx_constant` errors. Test code was cleaner than assumed.

### The one failure: `cargo fmt --check` was already red

Step 6 listed "`cargo fmt --check` clean" as acceptance. It is **not** clean -
but it was not clean before A2 either, and **none of the drift is in files A2
touched**.

- **49 rustfmt hunks across 16 files.** Worst offenders:
  `src/processors/render.rs` (13), `src/resolvers/mod.rs` (6),
  `src/processors/base.rs` (5), `src/processors/appending.rs` (5).
- A2 modified `src/version.rs`, `src/loader.rs`, `src/validators/mod.rs`,
  `tests/processor_test.rs`, `Cargo.toml`, `Makefile`. **Zero** of these appear
  in the drift list.
- Confirmed pre-existing by running `rustfmt --check` against the `git show`
  content of `src/processors/render.rs` at commit `4d9f4da` ("fix: p1 issues",
  three commits back): **13 hunks, identical to today's count.** The drift is
  untouched and predates A1.
- A2 in fact *reduced* drift: `tests/processor_test.rs` had pre-existing
  formatting problems that the edits normalised, which is why it is absent from
  the list.

This is not an A2 regression, and fixing it means a 49-hunk whitespace-only
diff across 16 files that A2 has no business touching. It was **escalated
rather than silently absorbed**, and then fixed in its own commit against a
clean tree - see Follow-up 1 for the result and the proof that the diff is
non-semantic.

### Follow-ups this exposed

1. **The Rust formatting gate has never passed.** Needs its own task. Note that
   the 16 drifted files do **not** include `src/validators/mod.rs` or
   `src/loader.rs`, so a blanket `cargo fmt` would not collide with the pending
   C1 / C2 / B1 / B2 / B3 edit regions - it can be sequenced freely.

   **RESOLVED (post-A2, separate commit).** `cargo fmt` was run against a clean
   tree immediately after A2 landed as `e6eae96`. Result: 16 files changed,
   150 insertions / 145 deletions, exactly the predicted set. `make format`,
   `make lint`, and `cargo build` all pass, and the suite is still
   **133/133**.

   The diff was proved non-semantic by successively normalising both the `HEAD`
   and working-tree content of all 16 files and comparing:

   | Normalisation | Result | What the surviving diff was |
   |---|---|---|
   | strip all whitespace | differs | trailing comma added by a broken-up call (`expressions/mod.rs:622`) |
   | + strip commas | differs | redundant braces dropped from single-expression match arms (`processors/base.rs`, `appending.rs`) |
   | + strip braces | differs | `pub use base::{...}` alphabetised (`processors/mod.rs`) |
   | + sort characters | **identical** | nothing - remainder is pure reordering |

   So every change falls into one of rustfmt's four inert categories:
   reflow, trailing commas, redundant match-arm braces, and `use`-list
   alphabetisation (`reorder_imports` is on by default). No identifier,
   operator, or literal changed.

   Worth noting the gate is only deterministic now *because* of A2's Q3
   toolchain pin: rustfmt is versioned with the toolchain (`rustfmt 1.9.0-stable`
   ships with `1.95.0`), so an unpinned `cargo fmt --check` would drift for the
   same reason clippy did.
2. **`make lint` means opposite things in Java and Rust.** `java/Makefile`
   defines `lint: mvn spotless:check` (a *formatting* check) and
   `format: mvn spotless:apply` (the *fixer*). `rust/Makefile` defines
   `lint: cargo clippy` (semantic lints), `format: cargo fmt --check` (a check),
   and `format-fix: cargo fmt`. So Java's `format` mutates while Rust's `format`
   only checks - an inverted verb between the two `make format` targets, and a
   trap for anyone moving between them. Worth reconciling.
3. **Java's spotless gate could not be verified here.** `mvn -o spotless:check`
   fails at plugin-prefix resolution because the plugin descriptor was never
   cached offline. Sandbox limitation, not a code defect. Related to E1.
4. **Six `#[allow(dead_code)]` markers are now outstanding**, each tagged
   `TODO(B1)`, `TODO(B2)`, or `TODO(B3)`. Each naming task must remove its own
   marker; the allows are scoped per-item so unrelated dead code still fails the
   gate.

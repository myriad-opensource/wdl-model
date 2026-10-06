# B3 — Dead loader scaffolding

**Scope:** `rust/src/loader.rs` only. Pure deletion; no behaviour change.
**Effort:** ~0.1d.

---

## 1. What the master plan says

`updated_plan_20260928.md` Task B3 lists two warnings:

```
warning: variants `ImportStandard`, `ImportStar`, `ImportMembers`, and
         `StructMember` are never constructed   (loader.rs:325–331)
warning: method `find_enum_idx` is never used   (loader.rs:941)
```

and prescribes: *"Confirm no path constructs them (the compiler already asserts
this), then **delete** them."*

---

## 2. Verification — why deletion is correct

The in-code comments contradict the plan. `loader.rs:329-330` says:

```rust
// TODO(B3): the loader never constructs these three — the corresponding
// import-building paths are unreachable. Kept for B3, which wires them up.
```

*"which wires them up"* implies B3 should **implement** something. It should not.
These are not missing features — they are vestiges of an abandoned design. Each
job is already done by a different, working mechanism:

| Dead item | Who actually does the job | Evidence it works |
|---|---|---|
| `StackItem::ImportStandard` | `visit_importStatementStandard` (`:1151`) builds `WdlImportStandard` and pushes straight onto `document.elements` | `import_validation_test.rs` (21 cases) |
| `StackItem::ImportStar` | `visit_importStatementStar` (`:1169`), same direct pattern | `star_members` fixture |
| `StackItem::ImportMembers` | `visit_importStatementMembers` (`:1189`), same direct pattern | `star_members`, `unknown_member` fixtures |
| `StackItem::StructMember` | `visit_structItemMemberDeclaration` (`:1283`) uses `find_struct_idx()` + `struct_at_mut()` to append in place | `processor_test.rs::supports_local_struct_and_enum_introspection_helpers` |
| `find_enum_idx` | nothing needs it — `visit_enumDefinition` (`:1315`) uses `drain_while_enum_choice()` + `pop_enum()`, a *drain* pattern rather than struct's *find-index* pattern | `enum_choice_validation_test.rs` (14 cases) |

The `find_enum_idx` doc comment (*"the enum-building path that would need this is
not reachable yet"*) is likewise inaccurate: enums build fine, they simply use the
other of the two patterns. Nothing is "not reachable yet".

**Conclusion: the master plan is right and the code comments are wrong.** Delete.

---

## 3. Exact edits

1. **`enum StackItem` (`:327-344`)** — remove the four variants and the two
   now-stale `TODO(B3)` comment blocks. `ImportMember` (singular), `Struct`,
   `Enum`, `EnumChoice` all stay — they *are* constructed.
2. **`stack_item_name` (`:1046-1056`)** — remove the four corresponding match
   arms. This function feeds `pop_*` panic messages; the arms are otherwise
   unreachable string labels.
3. **`find_enum_idx` (`:935-944`)** — delete the whole function plus its doc
   comment and `#[allow(dead_code)]`. `find_struct_idx` (`:930`) stays — it has
   three live callers (`:1283`, `:1293`, `:1305`).

### Explicitly *not* touched

- `use` statements. `WdlImportStandard` / `WdlImportStar` / `WdlImportMembers`
  (`:44-48`) and `WdlStructMember` (`:23-26`) remain imported — all four are still
  constructed directly by the visitor methods above. Removing the `StackItem`
  variants does **not** orphan the imports.
- `pop_import_member` / `drain_while_import_member` (`:521`, `:774`) — both
  operate on `StackItem::ImportMember`, which survives.

---

## 4. Risk

Essentially nil. `StackItem` is a private enum in a single module; the compiler
already proves the variants are never constructed, and `rustc`'s exhaustiveness
checking will catch any match arm I miss. The only way to get this wrong is to
delete a variant that *is* used, which fails to compile immediately.

---

## 5. Acceptance

- The five warnings are gone with **no** `#[allow(dead_code)]` added.
- `cargo clippy --offline --all-targets -- -D warnings` clean.
- Suite still **160 passing, 0 failing** — no test should change, since no
  behaviour changes. A test that *does* change would mean I deleted something live.
- No new tests. There is no observable behaviour to pin; the existing suite
  plus the compiler are the verification. (See §7 Q3.)

---

## 6. Effect on Task A2

`updated_plan_20260928.md` A2 §Fix item 6 says A2 "is complete only after B1–B3
land", listing: `is_compatible_with` ×2, `merge_types`, `find_enum_idx`,
`value_type_wdl`, and the four `StackItem` variants.

After B3, all of those are resolved **except `merge_types`** (B2). So A2 closes
when B2 lands, not when B3 does — unless Q1 below changes the inventory.

---

## 7. Questions

### Q1 — `drain_while_declaration` is dead too, and the plan doesn't mention it

`loader.rs:783` carries a bare `#[allow(dead_code)]` with no `TODO`:

```rust
#[allow(dead_code)]
fn drain_while_declaration(&mut self) -> Vec<WdlDeclaration> { … }
```

It is referenced nowhere in the crate. `git log -S` dates it to `e96c8f4`
("through phase 5"), i.e. it arrived already silenced — A2 did not add it, and it
is absent from both A2's inventory and B3's.

It is the same class of thing as `find_enum_idx`: an unused stack helper from the
abandoned design.

- **(a)** Delete it in B3. Same category, same file, same justification; leaves
  `loader.rs` with zero dead-code suppressions.
- **(b)** Leave it. Strictly out of the master plan's stated B3 scope.

I lean **(a)** — otherwise B3 declares "dead loader scaffolding" removed while
leaving a piece of it behind, and a bare `#[allow(dead_code)]` survives in a file
we just cleaned.

### Q2 — Commit B1 first?

B1 is complete and validated but **uncommitted** (`rust/src/validators/mod.rs`,
`rust/tests/enum_choice_validation_test.rs`). B3 touches only `rust/src/loader.rs`,
so there is no file overlap and no technical conflict — but the two would land as
one mixed commit unless B1 is committed first.

- **(a)** Commit B1 now, then do B3 as its own commit.
- **(b)** Do B3 and commit both together.
- **(c)** Leave both uncommitted; you'll handle it.

I lean **(a)**.

### Q3 — Confirm no tests expected?

B3 deletes unreachable code, so there is no behaviour to test — any new test
would be vacuous. Verification is the compiler plus the unchanged 160-test suite.
Confirm that's acceptable, or say what you'd want pinned instead.

---

## 8. Outcome

**Done.** Pure deletion: **35 lines removed, 0 added** in `rust/src/loader.rs`.
Suite **160 passing, 0 failing** — unchanged from B1, as required. `cargo clippy
--offline --all-targets -- -D warnings` clean, `cargo fmt --check` clean.

### Decisions

- **Q1 → (a)**: `drain_while_declaration` deleted along with the plan's five items.
- **Q2**: B1 committed separately by the user (`efc3f64`); B3 lands on a clean tree.
- **Q3 → confirmed**: no new tests.

### What was removed

1. `StackItem::{ImportStandard, ImportStar, ImportMembers, StructMember}` and the
   two stale `TODO(B3)` comment blocks.
2. The four corresponding arms in `stack_item_name`.
3. `find_enum_idx` (+ doc comment and `#[allow]`).
4. `drain_while_declaration` (+ `#[allow]`) — per Q1.

### Verification notes

- **§3's "do not touch the `use` statements" prediction held.** Clippy reported no
  unused imports: `WdlImportStandard` / `WdlImportStar` / `WdlImportMembers` and
  `WdlStructMember` are all still constructed directly by the visitor methods,
  and `WdlDeclaration` survives via `pop_declaration`.
- `pop_declaration` was checked before deleting `drain_while_declaration` — it
  keeps a live caller at `visit_inputSection` (`loader.rs:1673`), so it stays.
- `find_struct_idx` retained: three live callers (`:1283`, `:1293`, `:1305`).
- No test changed, which is the intended signal. Any test movement here would
  have meant something live was deleted.

### Dead-code inventory after B3

`loader.rs` now has **zero** `#[allow(dead_code)]`. Exactly one remains in the
whole crate: `merge_types` (`validators/mod.rs:423`), owned by **B2**.

So A2's "complete only after B1–B3 land" checklist now hinges solely on B2 —
noted in §6 and recorded in `updated_plan_20260928.md`.

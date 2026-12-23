//! `write_json` non-`String` map-key detection.
//!
//! JSON object keys are strings, so `write_json` rejects any argument that
//! contains a `Map` whose keys are not `String` (`write_json_fail.wdl` in every
//! spec version). Java detects this in `WdlExpressionValidator
//! .containsNonStringMapKey` (`:423`), which descends through array, map, pair,
//! object, and struct literals and follows variables to their constant-folded
//! values. Rust originally checked only a map literal passed directly as the
//! argument.
//!
//! Every expectation below was measured against Java's base `WdlValidator`
//! except the three in the final section, where Rust deliberately differs.

use wdl_model::errors::{WdlErrorCode, WdlSemanticError};
use wdl_model::loader::load_from_str;
use wdl_model::validators::WdlValidator;

const MESSAGE: &str = "write_json: map keys must be strings";

fn validate(src: &str) -> Vec<WdlSemanticError> {
    let doc =
        load_from_str(src).unwrap_or_else(|e| panic!("parse failed: {e}\n--- source ---\n{src}"));
    let mut validator = WdlValidator::new();
    let _ = validator.validate(&doc);
    validator.errors().to_vec()
}

fn assert_rejects(src: &str) {
    let errors = validate(src);
    assert!(
        errors
            .iter()
            .any(|e| e.code == WdlErrorCode::InvalidFunctionArguments && e.message == MESSAGE),
        "expected a write_json map-key error, got: {errors:?}\n--- source ---\n{src}"
    );
}

fn assert_accepts(src: &str) {
    let errors = validate(src);
    assert!(
        errors.is_empty(),
        "expected zero diagnostics, got: {errors:?}\n--- source ---\n{src}"
    );
}

/// Wraps `body` in a minimal 1.3 workflow.
fn wf(body: &str) -> String {
    format!("version 1.3\n\nworkflow w {{\n{body}\n}}\n")
}

// ─── Map literal passed directly ─────────────────────────────────────────────

#[test]
fn rejects_int_key_literal() {
    assert_rejects(&wf(r#"  File f = write_json({1: "a"})"#));
}

#[test]
fn rejects_float_key_literal() {
    assert_rejects(&wf(r#"  File f = write_json({1.5: "a"})"#));
}

#[test]
fn rejects_int_typed_variable_key() {
    assert_rejects(&wf(
        "  input {\n    Int k\n  }\n  File f = write_json({k: \"a\"})",
    ));
}

#[test]
fn accepts_string_key_literal() {
    assert_accepts(&wf(r#"  File f = write_json({"a": 1})"#));
}

// ─── Nested inside literals ──────────────────────────────────────────────────

#[test]
fn rejects_map_nested_in_map_value() {
    assert_rejects(&wf(r#"  File f = write_json({"a": {1: "b"}})"#));
}

#[test]
fn rejects_map_nested_in_array_literal() {
    assert_rejects(&wf(r#"  File f = write_json([{1: "a"}])"#));
}

#[test]
fn rejects_map_nested_in_pair_literal() {
    assert_rejects(&wf(r#"  File f = write_json((1, {2: "a"}))"#));
}

#[test]
fn rejects_map_nested_in_object_literal() {
    assert_rejects(&wf(r#"  File f = write_json(object { a: {1: "x"} })"#));
}

#[test]
fn rejects_map_nested_in_struct_literal() {
    assert_rejects(
        "version 1.3\n\nstruct S {\n  Map[Int, String] m\n}\n\n\
         workflow w {\n  File f = write_json(S { m: {1: \"a\"} })\n}\n",
    );
}

// ─── Through variables (constant-folded values) ──────────────────────────────

#[test]
fn rejects_variable_bound_to_int_key_map() {
    assert_rejects(&wf(
        "  Map[Int, String] m = {1: \"a\"}\n  File f = write_json(m)",
    ));
}

/// The shape of the spec's `write_json_fail.wdl`.
#[test]
fn rejects_variable_bound_to_pair_containing_int_key_map() {
    assert_rejects(&wf(
        "  Pair[Int, Map[Int, String]] x = (1, {2: \"hello\"})\n  File f = write_json(x)",
    ));
}

#[test]
fn rejects_variable_bound_to_array_of_int_key_maps() {
    assert_rejects(&wf(
        "  Array[Map[Int, String]] xs = [{1: \"a\"}]\n  File f = write_json(xs)",
    ));
}

#[test]
fn accepts_variable_bound_to_string_key_map() {
    assert_accepts(&wf(
        "  Map[String, Int] m = {\"a\": 1}\n  File f = write_json(m)",
    ));
}

/// No folded value exists for an unbound input, so there is nothing to
/// inspect. Java accepts this too: the check is value-based, not type-based.
#[test]
fn accepts_unbound_input_even_with_int_key_map_type() {
    assert_accepts(&wf(
        "  input {\n    Map[Int, String] m\n  }\n  File f = write_json(m)",
    ));
}

// ─── Deliberate differences from Java ────────────────────────────────────────

/// Java rejects this: it constant-evaluates every map-literal key and treats
/// an unfoldable one (here an unbound `String` input) as non-`String`. The key
/// is typed `String`, so it serializes fine.
#[test]
fn accepts_string_typed_variable_key_unlike_java() {
    assert_accepts(&wf(
        "  input {\n    String k\n  }\n  File f = write_json({k: 1})",
    ));
}

/// Java rejects this for the same reason: `"a" + "b"` is not constant-folded.
#[test]
fn accepts_string_concatenation_key_unlike_java() {
    assert_accepts(&wf(r#"  File f = write_json({"a" + "b": 1})"#));
}

/// Java accepts this: its evaluator folds a pair with any unknown side to
/// `UNKNOWN`, discarding the fully known `{1: "a"}` on the right. Rust's
/// evaluator keeps the known side, so the `Int` key is still found.
#[test]
fn rejects_pair_with_unknown_side_unlike_java() {
    assert_rejects(&wf(
        "  input {\n    Int i\n  }\n  Pair[Int, Map[Int, String]] p = (i, {1: \"a\"})\n  File f = write_json(p)",
    ));
}

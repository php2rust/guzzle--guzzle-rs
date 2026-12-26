//! Upstream: guzzlehttp/guzzle tests/Handler/TransferByteCounterTest.php

use php2rs_compatibility_tools::value::{PhpArray, Thrown, Value};
use php2rs_guzzle_guzzle::handler::transfer_byte_counter::{add, progress_value_to_int};
use rstest::rstest;

use crate::support::std_class;

const OVERFLOW: &str =
    "Progress byte count exceeds the maximum integer size supported on this platform";

#[track_caller]
fn assert_thrown(result: Result<i64, Thrown>, class: &str, message: &str) {
    let e = result.unwrap_err();
    assert_eq!((&*e.class, &*e.message.to_string()), (class, message));
}

#[rstest]
#[case::zero_int(Value::Int(0), 0)]
#[case::small_int(Value::Int(42), 42)]
#[case::int_max(Value::Int(i64::MAX), i64::MAX)]
#[case::zero_float(Value::Float(0.0), 0)]
#[case::small_float(Value::Float(10.0), 10)]
#[case::megabyte_float(Value::Float(1_048_576.0), 1_048_576)]
fn test_progress_value_narrows_to_int(#[case] value: Value, #[case] expected: i64) {
    assert_eq!(progress_value_to_int(&value), Ok(expected));
}

#[rstest]
#[case::negative_int(Value::Int(-1))]
#[case::int_min(Value::Int(i64::MIN))]
#[case::negative_float(Value::Float(-1.0))]
#[case::positive_infinity(Value::Float(f64::INFINITY))]
#[case::negative_infinity(Value::Float(f64::NEG_INFINITY))]
#[case::not_a_number(Value::Float(f64::NAN))]
#[case::finite_above_max(Value::Float(1.0e19))]
fn test_progress_value_rejects_out_of_range_values(#[case] value: Value) {
    assert_thrown(progress_value_to_int(&value), "OverflowException", OVERFLOW);
}

#[rstest]
#[case::numeric_string(Value::from("5"))]
#[case::empty_string(Value::from(""))]
#[case::null(Value::Null)]
#[case::array(Value::Array(PhpArray::new()))]
#[case::bool_true(Value::Bool(true))]
#[case::bool_false(Value::Bool(false))]
#[case::object(std_class())]
fn test_progress_value_rejects_non_numeric_values(#[case] value: Value) {
    assert_thrown(
        progress_value_to_int(&value),
        "UnexpectedValueException",
        "Progress byte count must be an integer or float",
    );
}

#[test]
fn test_progress_float_at_int_max_boundary_is_rejected_on_sixty_four_bit() {
    // (float) PHP_INT_MAX rounds up to 2**63, which is not greater than
    // PHP_INT_MAX after float promotion, so reject it before casting.
    #[expect(clippy::cast_precision_loss, reason = "as PHP rounds it")]
    let value = Value::Float(i64::MAX as f64);
    assert_thrown(progress_value_to_int(&value), "OverflowException", OVERFLOW);
}

#[rstest]
#[case::zero_plus_zero(0, 0, 0)]
#[case::zero_plus_delta(0, 5, 5)]
#[case::mid_range(5, 7, 12)]
#[case::reaches_int_max(i64::MAX - 1, 1, i64::MAX)]
fn test_add_returns_sum(#[case] current: i64, #[case] delta: i64, #[case] expected: i64) {
    assert_eq!(add(current, delta, "unused"), Ok(expected));
}

#[rstest]
#[case::one_past_max(i64::MAX, 1)]
#[case::two_past_max_minus_one(i64::MAX - 1, 2)]
#[case::max_plus_max(i64::MAX, i64::MAX)]
#[case::negative_current(-1, 0)]
#[case::negative_delta(0, -1)]
#[case::both_negative(-1, -1)]
fn test_add_rejects_overflow_and_negative_operands(#[case] current: i64, #[case] delta: i64) {
    assert_thrown(
        add(current, delta, "byte ceiling reached"),
        "OverflowException",
        "byte ceiling reached",
    );
}

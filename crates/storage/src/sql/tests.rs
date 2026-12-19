//! Tests for owned row values and their conversions.
use super::*;

fn conversion_message(error: Error) -> String {
    match error {
        Error::ConversionFailure(message) => message,
        other => panic!("expected ConversionFailure, got {other:?}"),
    }
}

#[test]
fn column_count_is_the_number_of_values_in_the_row() {
    assert_eq!(Row(Vec::new()).column_count(), 0);
    let row = Row(vec![
        Value::Integer(1),
        Value::Text("two".into()),
        Value::Null,
    ]);
    assert_eq!(row.column_count(), 3);
}

#[test]
fn bool_is_true_for_every_nonzero_integer_and_false_for_zero() {
    assert!(!bool::from_value(Value::Integer(0)).unwrap());
    assert!(bool::from_value(Value::Integer(1)).unwrap());
    assert!(bool::from_value(Value::Integer(-1)).unwrap());
    assert!(bool::from_value(Value::Integer(i64::MAX)).unwrap());
    let row = Row(vec![Value::Integer(0), Value::Integer(2)]);
    assert!(!row.get::<bool>(0).unwrap());
    assert!(row.get::<bool>(1).unwrap());
}

#[test]
fn bool_from_a_non_integer_is_a_type_mismatch() {
    for value in [Value::Null, Value::Text("1".into()), Value::Real(1.0)] {
        let error = bool::from_value(value).unwrap_err();
        assert_eq!(conversion_message(error), "column type mismatch");
    }
}

#[test]
fn option_maps_null_to_none_and_converts_every_other_value() {
    assert_eq!(Option::<i64>::from_value(Value::Null).unwrap(), None);
    assert_eq!(
        Option::<i64>::from_value(Value::Integer(42)).unwrap(),
        Some(42)
    );
    assert_eq!(
        Option::<String>::from_value(Value::Text("text".into())).unwrap(),
        Some("text".to_string())
    );
    assert_eq!(
        Option::<bool>::from_value(Value::Integer(0)).unwrap(),
        Some(false)
    );
    let error = Option::<i64>::from_value(Value::Text("42".into())).unwrap_err();
    assert_eq!(conversion_message(error), "column type mismatch");
}

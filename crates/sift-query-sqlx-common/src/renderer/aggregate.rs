use sift_query_core::{AggregateFn, ValueType};

use super::RenderError;

pub(super) fn render_aggregate(function: AggregateFn, field: &str) -> String {
    match function {
        AggregateFn::Sum => format!("SUM({field})"),
        AggregateFn::Avg => format!("AVG({field})"),
        AggregateFn::Min => format!("MIN({field})"),
        AggregateFn::Max => format!("MAX({field})"),
        AggregateFn::Custom(aggregate) => aggregate.template().replace("{field}", field),
    }
}

pub(super) fn supports_aggregate(function: AggregateFn, value_type: ValueType) -> bool {
    match function {
        AggregateFn::Sum | AggregateFn::Avg => {
            if matches!(
                value_type,
                ValueType::I32 | ValueType::I64 | ValueType::F32 | ValueType::F64
            ) {
                return true;
            }
            #[cfg(feature = "decimal")]
            if matches!(value_type, ValueType::Decimal) {
                return true;
            }
            false
        }
        AggregateFn::Min | AggregateFn::Max => {
            if matches!(
                value_type,
                ValueType::Bool
                    | ValueType::I32
                    | ValueType::I64
                    | ValueType::F32
                    | ValueType::F64
                    | ValueType::Text
            ) {
                return true;
            }
            #[cfg(feature = "decimal")]
            if matches!(value_type, ValueType::Decimal) {
                return true;
            }
            #[cfg(feature = "chrono")]
            if matches!(
                value_type,
                ValueType::Date | ValueType::Time | ValueType::DateTime | ValueType::Timestamp
            ) {
                return true;
            }
            #[cfg(feature = "uuid")]
            if matches!(value_type, ValueType::Uuid) {
                return true;
            }
            false
        }
        AggregateFn::Custom(_) => true,
    }
}

/// Returns the SQL driver's result type for a summary request.
pub fn summary_output_type(
    function: AggregateFn,
    input: ValueType,
) -> Result<ValueType, RenderError> {
    let output = match function {
        AggregateFn::Sum => match input {
            ValueType::I32 | ValueType::I64 => ValueType::I64,
            ValueType::F32 | ValueType::F64 => ValueType::F64,
            #[cfg(feature = "decimal")]
            ValueType::Decimal => ValueType::Decimal,
            _ => {
                return Err(RenderError::InvalidCondition(
                    "field type does not support SUM".to_owned(),
                ));
            }
        },
        AggregateFn::Avg => match input {
            ValueType::I32 | ValueType::I64 | ValueType::F32 | ValueType::F64 => ValueType::F64,
            #[cfg(feature = "decimal")]
            ValueType::Decimal => ValueType::Decimal,
            _ => {
                return Err(RenderError::InvalidCondition(
                    "field type does not support AVG".to_owned(),
                ));
            }
        },
        AggregateFn::Min | AggregateFn::Max => input,
        AggregateFn::Custom(aggregate) => aggregate.output_type(),
    };
    Ok(output)
}

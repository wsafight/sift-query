use sift_query_core::{RowValue, ScalarValue, ValueType};
use sqlx::Database;

use crate::{Dialect, SearchError};

/// Compile-time backend selection, with driver-specific binding and decoding.
/// Implementations must agree with the renderer's logical type contract.
pub trait Backend: std::fmt::Debug + Clone + Send + Sync + 'static {
    type Database: Database;
    const DIALECT: Dialect;

    fn arguments(
        values: &[ScalarValue],
    ) -> Result<<Self::Database as Database>::Arguments, SearchError>;

    fn decode(
        row: &<Self::Database as Database>::Row,
        column: &str,
        value_type: ValueType,
    ) -> Result<RowValue, SearchError>;

    /// Decodes a projected column by positional index when its name matches
    /// `column`, avoiding per-cell column-name hash lookups on hot paths.
    fn decode_index(
        row: &<Self::Database as Database>::Row,
        _index: usize,
        column: &str,
        value_type: ValueType,
    ) -> Result<RowValue, SearchError> {
        Self::decode(row, column, value_type)
    }

    fn decode_summary(
        row: &<Self::Database as Database>::Row,
        column: &str,
        value_type: ValueType,
    ) -> Result<RowValue, SearchError> {
        Self::decode(row, column, value_type)
    }

    fn count(row: &<Self::Database as Database>::Row) -> Result<i64, SearchError>;
}

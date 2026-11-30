use std::marker::PhantomData;

use crate::{FieldId, FieldRef, IntoScalarValue, ParamError, ScalarValue, SearchEntity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TimeBucketUnit {
    Hour,
    Day,
    Week,
    Month,
}

impl TimeBucketUnit {
    #[must_use]
    pub const fn sql_name(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TimeBucketRequest<E: SearchEntity> {
    field: FieldId,
    schema_fingerprint: u64,
    unit: TimeBucketUnit,
    timezone: &'static str,
    #[cfg(feature = "chrono")]
    fill_missing: Option<(chrono::NaiveDateTime, chrono::NaiveDateTime)>,
    _entity: PhantomData<fn() -> E>,
}

#[cfg(feature = "chrono")]
const MAX_FILL_MISSING_BUCKETS: usize = 1_000;

impl<E: SearchEntity> TimeBucketRequest<E> {
    pub fn new<T, K>(
        field: FieldRef<E, T, K>,
        unit: TimeBucketUnit,
        timezone: &'static str,
    ) -> Result<Self, ParamError> {
        if E::META.field(field.id()).is_none() {
            return Err(ParamError::UnknownField(format!("#{}", field.id().0)));
        }
        if timezone.is_empty()
            || timezone.len() > 64
            || timezone.contains("--")
            || !timezone.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'-' | b'+' | b':')
            })
        {
            return Err(ParamError::InvalidValue {
                field: "timezone".to_owned(),
                reason: "timezone contains an unsafe token".to_owned(),
            });
        }
        Ok(Self {
            field: field.id(),
            schema_fingerprint: E::META.schema_fingerprint,
            unit,
            timezone,
            #[cfg(feature = "chrono")]
            fill_missing: None,
            _entity: PhantomData,
        })
    }

    /// Fills missing zero-count buckets across the closed `[start, end]` range
    /// truncated to [`Self::unit`]. The range is capped at 1000 buckets to
    /// protect memory and response size budgets.
    #[cfg(feature = "chrono")]
    pub fn with_fill_missing(
        mut self,
        start: chrono::NaiveDateTime,
        end: chrono::NaiveDateTime,
    ) -> Result<Self, ParamError> {
        if start > end {
            return Err(ParamError::InvalidValue {
                field: "bucket.fill_missing".to_owned(),
                reason: "start must be less than or equal to end".to_owned(),
            });
        }
        let start_trunc = truncate_time_bucket(start, self.unit);
        let end_trunc = truncate_time_bucket(end, self.unit);
        let mut current = start_trunc;
        let mut count = 0usize;
        while current <= end_trunc {
            count += 1;
            if count > MAX_FILL_MISSING_BUCKETS {
                return Err(ParamError::TooComplex("time bucket fill_missing range"));
            }
            let Some(next) = advance_time_bucket(current, self.unit) else {
                return Err(ParamError::InvalidValue {
                    field: "bucket.fill_missing".to_owned(),
                    reason: "time bucket range overflowed supported date bounds".to_owned(),
                });
            };
            current = next;
        }
        self.fill_missing = Some((start_trunc, end_trunc));
        Ok(self)
    }

    /// Applies gap-filling to database-returned bucket entries if configured via
    /// [`Self::with_fill_missing`]. Preserves any explicit `"null"` or
    /// out-of-range buckets after the filled sequence.
    #[must_use]
    pub fn apply_fill_missing(&self, entries: Vec<BucketEntry>) -> Vec<BucketEntry> {
        #[cfg(feature = "chrono")]
        {
            let Some((start, end)) = self.fill_missing else {
                return entries;
            };
            let mut counts: indexmap::IndexMap<String, i64> = entries
                .into_iter()
                .map(|entry| (entry.label, entry.count))
                .collect();
            let mut filled = Vec::new();
            let mut current = start;
            while current <= end {
                let label = current.format("%Y-%m-%d %H:%M:%S").to_string();
                let count = counts.shift_remove(&label).unwrap_or(0);
                filled.push(BucketEntry::new(label, count));
                let Some(next) = advance_time_bucket(current, self.unit) else {
                    break;
                };
                current = next;
            }
            for (label, count) in counts {
                filled.push(BucketEntry::new(label, count));
            }
            filled
        }
        #[cfg(not(feature = "chrono"))]
        {
            entries
        }
    }

    #[must_use]
    pub const fn field_id(&self) -> FieldId {
        self.field
    }
    #[must_use]
    pub const fn schema_fingerprint(&self) -> u64 {
        self.schema_fingerprint
    }
    #[must_use]
    pub const fn unit(&self) -> TimeBucketUnit {
        self.unit
    }
    #[must_use]
    pub const fn timezone(&self) -> &'static str {
        self.timezone
    }
}

#[cfg(feature = "chrono")]
fn truncate_time_bucket(dt: chrono::NaiveDateTime, unit: TimeBucketUnit) -> chrono::NaiveDateTime {
    use chrono::{Datelike, Timelike};
    let date = dt.date();
    match unit {
        TimeBucketUnit::Hour => date
            .and_hms_opt(dt.time().hour(), 0, 0)
            .expect("valid hour truncation"),
        TimeBucketUnit::Day => date.and_hms_opt(0, 0, 0).expect("valid day truncation"),
        TimeBucketUnit::Week => {
            let days_from_monday = i64::from(date.weekday().num_days_from_monday());
            let monday = date - chrono::Duration::days(days_from_monday);
            monday.and_hms_opt(0, 0, 0).expect("valid week truncation")
        }
        TimeBucketUnit::Month => chrono::NaiveDate::from_ymd_opt(date.year(), date.month(), 1)
            .expect("valid month start")
            .and_hms_opt(0, 0, 0)
            .expect("valid month truncation"),
    }
}

#[cfg(feature = "chrono")]
fn advance_time_bucket(
    dt: chrono::NaiveDateTime,
    unit: TimeBucketUnit,
) -> Option<chrono::NaiveDateTime> {
    use chrono::Datelike;
    match unit {
        TimeBucketUnit::Hour => dt.checked_add_signed(chrono::Duration::hours(1)),
        TimeBucketUnit::Day => dt.checked_add_signed(chrono::Duration::days(1)),
        TimeBucketUnit::Week => dt.checked_add_signed(chrono::Duration::weeks(1)),
        TimeBucketUnit::Month => {
            let date = dt.date();
            let (year, month) = if date.month() == 12 {
                (date.year().checked_add(1)?, 1)
            } else {
                (date.year(), date.month() + 1)
            };
            chrono::NaiveDate::from_ymd_opt(year, month, 1)?.and_hms_opt(0, 0, 0)
        }
    }
}

#[derive(Debug, Clone)]
pub struct NumericBucketRequest<E: SearchEntity> {
    field: FieldId,
    schema_fingerprint: u64,
    boundaries: Vec<ScalarValue>,
    _entity: PhantomData<fn() -> E>,
}

impl<E: SearchEntity> NumericBucketRequest<E> {
    pub fn new<T, K, V, I>(field: FieldRef<E, T, K>, boundaries: I) -> Result<Self, ParamError>
    where
        V: IntoScalarValue,
        I: IntoIterator<Item = V>,
    {
        let boundaries = boundaries
            .into_iter()
            .map(IntoScalarValue::into_scalar_value)
            .collect::<Vec<_>>();
        if boundaries.is_empty() || boundaries.len() > 1_000 {
            return Err(ParamError::InvalidValue {
                field: "bucket.boundaries".to_owned(),
                reason: "boundaries must contain between 1 and 1000 values".to_owned(),
            });
        }
        let value_type = boundaries[0].value_type();
        let Some(field_meta) = E::META.field(field.id()) else {
            return Err(ParamError::UnknownField(format!("#{}", field.id().0)));
        };
        if !matches!(
            value_type,
            crate::ValueType::I32
                | crate::ValueType::I64
                | crate::ValueType::F32
                | crate::ValueType::F64
        ) || field_meta.value_type != value_type
            || boundaries
                .iter()
                .any(|value| value.value_type() != value_type)
        {
            return Err(ParamError::InvalidValue {
                field: "bucket.boundaries".to_owned(),
                reason: "numeric boundaries must use one numeric value type".to_owned(),
            });
        }
        if boundaries.iter().any(|value| {
            matches!(value, ScalarValue::F32(v) if !v.is_finite())
                || matches!(value, ScalarValue::F64(v) if !v.is_finite())
        }) {
            return Err(ParamError::InvalidValue {
                field: "bucket.boundaries".to_owned(),
                reason: "numeric boundaries must be finite".to_owned(),
            });
        }
        if boundaries
            .windows(2)
            .any(|pair| !scalar_lt(&pair[0], &pair[1]))
        {
            return Err(ParamError::InvalidValue {
                field: "bucket.boundaries".to_owned(),
                reason: "boundaries must be strictly increasing".to_owned(),
            });
        }
        Ok(Self {
            field: field.id(),
            schema_fingerprint: E::META.schema_fingerprint,
            boundaries,
            _entity: PhantomData,
        })
    }

    #[must_use]
    pub const fn field_id(&self) -> FieldId {
        self.field
    }
    #[must_use]
    pub const fn schema_fingerprint(&self) -> u64 {
        self.schema_fingerprint
    }
    #[must_use]
    pub fn boundaries(&self) -> &[ScalarValue] {
        &self.boundaries
    }
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum BucketRequest<E: SearchEntity> {
    Time(TimeBucketRequest<E>),
    Numeric(NumericBucketRequest<E>),
}

impl<E: SearchEntity> BucketRequest<E> {
    #[must_use]
    pub const fn field_id(&self) -> FieldId {
        match self {
            Self::Time(request) => request.field_id(),
            Self::Numeric(request) => request.field_id(),
        }
    }

    #[must_use]
    pub const fn schema_fingerprint(&self) -> u64 {
        match self {
            Self::Time(request) => request.schema_fingerprint(),
            Self::Numeric(request) => request.schema_fingerprint(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct BucketEntry {
    pub label: String,
    pub count: i64,
}

impl BucketEntry {
    #[must_use]
    pub fn new(label: String, count: i64) -> Self {
        Self { label, count }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct BucketResult {
    pub field: &'static str,
    pub buckets: Vec<BucketEntry>,
}

impl BucketResult {
    #[must_use]
    pub fn new(field: &'static str, buckets: Vec<BucketEntry>) -> Self {
        Self { field, buckets }
    }
}

fn scalar_lt(left: &ScalarValue, right: &ScalarValue) -> bool {
    match (left, right) {
        (ScalarValue::I32(left), ScalarValue::I32(right)) => left < right,
        (ScalarValue::I64(left), ScalarValue::I64(right)) => left < right,
        (ScalarValue::F32(left), ScalarValue::F32(right)) => left < right,
        (ScalarValue::F64(left), ScalarValue::F64(right)) => left < right,
        _ => false,
    }
}

#[doc(hidden)]
pub fn numeric_label(boundaries: &[ScalarValue], index: usize) -> String {
    if boundaries.is_empty() {
        return String::new();
    }
    if index == 0 {
        format!("<{}", boundaries[0].to_external_text())
    } else if index < boundaries.len() {
        format!(
            "[{}, {})",
            boundaries[index - 1].to_external_text(),
            boundaries[index].to_external_text()
        )
    } else {
        format!(">={}", boundaries[boundaries.len() - 1].to_external_text())
    }
}

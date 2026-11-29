use std::collections::BTreeMap;

use crate::policy::names::is_name;
use crate::{
    Condition, FieldKind, FieldMeta, Operator, ParamError, PredicateArena, PredicatePhase,
    QueryPolicy, ScalarValue, SearchEntity, ValueType,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ConditionKey<'a> {
    pub(super) group: Option<&'a str>,
    pub(super) field: &'a str,
}

#[derive(Clone, Copy)]
pub(super) enum FieldComponent {
    Value,
    Indexed(usize),
    Operator,
    IgnoreCase,
}

pub(super) struct ParsedFieldKey<'a> {
    pub(super) group: Option<&'a str>,
    pub(super) field: &'a str,
    pub(super) component: FieldComponent,
}

pub(super) fn parse_field_key(key: &str) -> Result<ParsedFieldKey<'_>, ParamError> {
    let (base, component) = if let Some(base) = key.strip_suffix("-op") {
        (base, FieldComponent::Operator)
    } else if let Some(base) = key.strip_suffix("-ic") {
        (base, FieldComponent::IgnoreCase)
    } else if let Some((base, suffix)) = key.rsplit_once('-') {
        if suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            let index = suffix
                .parse()
                .map_err(|_| ParamError::InvalidName(key.to_owned()))?;
            if suffix.len() > 1 && suffix.starts_with('0') {
                return Err(ParamError::InvalidName(key.to_owned()));
            }
            (base, FieldComponent::Indexed(index))
        } else {
            return Err(ParamError::UnknownParameter(key.to_owned()));
        }
    } else {
        (key, FieldComponent::Value)
    };

    let (group, field) = if let Some((group, field)) = base.split_once('.') {
        if field.contains('.') {
            return Err(ParamError::InvalidName(key.to_owned()));
        }
        (Some(group), field)
    } else {
        (None, base)
    };
    if field.len() > 64
        || !is_name(field)
        || group
            .as_ref()
            .is_some_and(|name| name.len() > 64 || !is_name(name))
    {
        return Err(ParamError::InvalidName(key.to_owned()));
    }
    Ok(ParsedFieldKey {
        group,
        field,
        component,
    })
}

pub(super) struct FieldAccumulator<'a> {
    meta: &'static FieldMeta,
    pub(super) group: Option<&'a str>,
    pub(super) field: &'a str,
    repeated: Vec<String>,
    indexed: BTreeMap<usize, String>,
    operator: Option<Operator>,
    ignore_case: Option<bool>,
}

impl<'a> FieldAccumulator<'a> {
    pub(super) fn new(meta: &'static FieldMeta, group: Option<&'a str>, field: &'a str) -> Self {
        Self {
            meta,
            group,
            field,
            repeated: Vec::new(),
            indexed: BTreeMap::new(),
            operator: None,
            ignore_case: None,
        }
    }

    fn display(&self) -> String {
        format_display(self.group, self.field)
    }

    pub(super) fn capture(
        &mut self,
        component: FieldComponent,
        value: &str,
        policy: &QueryPolicy,
    ) -> Result<(), ParamError> {
        match component {
            FieldComponent::Value => {
                if !self.indexed.is_empty() {
                    return Err(ParamError::ConflictingParameters(self.display()));
                }
                self.repeated.push(value.to_owned());
            }
            FieldComponent::Indexed(index) => {
                if !self.repeated.is_empty() {
                    return Err(ParamError::ConflictingParameters(self.display()));
                }
                if self.indexed.insert(index, value.to_owned()).is_some() {
                    return Err(ParamError::DuplicateParameter(format!(
                        "{}-{index}",
                        self.display()
                    )));
                }
            }
            FieldComponent::Operator => {
                let operator = Operator::parse(value)
                    .or_else(|| {
                        policy
                            .registered_operator(value)
                            .map(|registration| Operator::Custom(registration.operator))
                    })
                    .ok_or_else(|| ParamError::InvalidValue {
                        field: self.display(),
                        reason: format!("unknown operator {value}"),
                    })?;
                if self.operator.replace(operator).is_some() {
                    return Err(ParamError::DuplicateParameter(format!(
                        "{}-op",
                        self.display()
                    )));
                }
            }
            FieldComponent::IgnoreCase => {
                let ignore_case = match value {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(ParamError::InvalidValue {
                            field: self.display(),
                            reason: "ignore-case must be true or false".to_owned(),
                        });
                    }
                };
                if self.ignore_case.replace(ignore_case).is_some() {
                    return Err(ParamError::DuplicateParameter(format!(
                        "{}-ic",
                        self.display()
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn finish<E: SearchEntity>(
        self,
        max_values: usize,
        policy: &QueryPolicy,
    ) -> Result<Condition, ParamError> {
        let group = self.group;
        let field = self.field;
        if !self.meta.filterable {
            return Err(ParamError::NotFilterable(format_display(group, field)));
        }
        let operator = self.operator.unwrap_or(Operator::Eq);
        let allowed = match operator {
            Operator::Custom(custom) => {
                E::custom_operator_names(self.meta.id).contains(&custom.name())
                    && policy
                        .registered_operator(custom.name())
                        .is_some_and(|item| {
                            item.operator == custom && item.field_type == self.meta.value_type
                        })
            }
            builtin => self.meta.operators.contains(builtin),
        };
        if !allowed {
            return Err(ParamError::OperatorNotAllowed {
                field: format_display(group, field),
                operator: operator.short_name(),
            });
        }
        let raw_values = if self.indexed.is_empty() {
            self.repeated
        } else {
            let mut values = Vec::with_capacity(self.indexed.len());
            for (expected, (actual, value)) in self.indexed.into_iter().enumerate() {
                if actual != expected {
                    return Err(ParamError::NonContiguousIndex {
                        field: format_display(group, field),
                        expected,
                    });
                }
                values.push(value);
            }
            values
        };
        if raw_values.len() > max_values {
            return Err(ParamError::TooComplex("values per condition"));
        }
        if !operator.accepts_arity(raw_values.len()) {
            return Err(ParamError::WrongArity {
                field: format_display(group, field),
                operator: operator.short_name(),
                expected: operator.expected_arity(),
                actual: raw_values.len(),
            });
        }
        let ignore_case = self.ignore_case.unwrap_or(false);
        if ignore_case
            && (self.meta.value_type != ValueType::Text || !operator.supports_ignore_case())
        {
            return Err(ParamError::IgnoreCaseNotAllowed(format_display(
                group, field,
            )));
        }
        let input_type = operator.input_type(self.meta.value_type);
        let input_field = FieldMeta {
            value_type: input_type,
            ..*self.meta
        };
        let values = raw_values
            .iter()
            .map(|value| {
                if let Some(codec) = policy.codec_for::<E>(self.meta) {
                    let parsed = codec.parse(&input_field, value).map_err(|reason| {
                        ParamError::InvalidValue {
                            field: format_display(group, field),
                            reason,
                        }
                    })?;
                    if parsed.value_type() != input_type {
                        return Err(ParamError::InvalidValue {
                            field: format_display(group, field),
                            reason: "codec returned a value with the wrong field type".to_owned(),
                        });
                    }
                    if matches!(&parsed, ScalarValue::F32(value) if !value.is_finite())
                        || matches!(&parsed, ScalarValue::F64(value) if !value.is_finite())
                    {
                        return Err(ParamError::InvalidValue {
                            field: format_display(group, field),
                            reason: "codec returned a non-finite value".to_owned(),
                        });
                    }
                    Ok(parsed)
                } else {
                    ScalarValue::parse(input_type, value, self.field).map_err(|error| match error {
                        ParamError::InvalidValue { reason, .. } => ParamError::InvalidValue {
                            field: format_display(group, field),
                            reason,
                        },
                        other => other,
                    })
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        if values
            .iter()
            .map(ScalarValue::logical_weight)
            .sum::<usize>()
            > max_values
        {
            return Err(ParamError::TooComplex("values per condition"));
        }
        for value in &values {
            value.validate()?;
        }
        Ok(Condition {
            field: self.meta.id,
            operator,
            values,
            ignore_case,
            phase: if self.meta.kind == FieldKind::Aggregate {
                PredicatePhase::Group
            } else {
                PredicatePhase::Row
            },
        })
    }
}

fn format_display(group: Option<&str>, field: &str) -> String {
    group.map_or_else(|| field.to_owned(), |group| format!("{group}.{field}"))
}

pub(super) fn conditions_to_and(conditions: Vec<Condition>) -> PredicateArena {
    PredicateArena::combine_and(conditions.into_iter().map(PredicateArena::from_condition))
}

use std::collections::BTreeMap;

use indexmap::IndexMap;
use indexmap::map::Entry;
use sift_query_algorithm::BoundedCounter;

mod field;
mod group_expr;
mod options;

use crate::policy::names::is_name;
use crate::{
    CompatibilityPolicy, Condition, Operator, Paging, ParamError, PredicateArena, QueryPolicy,
    RawParams, SearchEntity, UserQuery,
};
use field::{ConditionKey, FieldAccumulator, conditions_to_and, parse_field_key};
use group_expr::parse_group_expression;
use options::{parse_order, parse_paging, parse_projection};

/// Strict parser from [`RawParams`] to an entity-bound query.
pub struct ParamParser<'policy> {
    policy: &'policy QueryPolicy,
}

impl<'policy> ParamParser<'policy> {
    pub fn new(policy: &'policy QueryPolicy) -> Result<Self, ParamError> {
        Ok(Self { policy })
    }

    pub fn parse<E: SearchEntity>(&self, raw: &RawParams) -> Result<UserQuery<E>, ParamError> {
        validate_raw_limits(raw, self.policy)?;
        let has_filters = self.policy.has_raw_filters();
        self.policy.validate_parse_prereqs::<E>(!has_filters)?;
        let raw = self.policy.apply_raw_filters::<E>(raw)?;
        if has_filters {
            validate_raw_limits(&raw, self.policy)?;
            self.policy.validate_entity_names::<E>()?;
        }
        let mut controls = Controls::default();
        let mut fields: IndexMap<ConditionKey<'_>, FieldAccumulator<'_>> =
            IndexMap::with_capacity(raw.len().min(self.policy.limits().max_conditions + 1));

        for (key, value) in raw.entries() {
            if controls.capture(self.policy, key, value)? {
                continue;
            }
            let parsed = parse_field_key(key)?;
            let Some(meta) = E::META.resolve_field(parsed.field) else {
                if self.policy.compatibility() == CompatibilityPolicy::BeanSearcher4812 {
                    continue;
                }
                return Err(ParamError::UnknownField(parsed.field.to_owned()));
            };
            let condition_key = ConditionKey {
                group: parsed.group,
                field: parsed.field,
            };
            let accumulator = match fields.entry(condition_key) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let key = *entry.key();
                    entry.insert(FieldAccumulator::new(meta, key.group, key.field))
                }
            };
            accumulator.capture(parsed.component, value, self.policy)?;
        }

        let predicate = self.build_predicate::<E>(fields, controls.group_expr)?;
        let projection = parse_projection::<E>(controls.only_select, controls.select_exclude)?;
        let order = parse_order::<E>(
            self.policy,
            controls.sort,
            controls.order,
            controls.order_by,
        )?;
        let paging = parse_paging::<E>(
            self.policy,
            controls.page,
            controls.size,
            controls.offset,
            controls.cursor,
            &order,
            predicate.fingerprint(),
        );
        validate_order_bind_budget::<E>(&predicate, &order, self.policy.limits())?;
        let (paging, force_empty) = match paging {
            Ok(paging) => (paging, false),
            Err(ParamError::PagingOutOfRange(_))
                if self.policy.compatibility() == CompatibilityPolicy::BeanSearcher4812 =>
            {
                (Paging::default(), true)
            }
            Err(error) => return Err(error),
        };

        Ok(UserQuery::from_parts(
            predicate,
            projection,
            order,
            paging,
            E::META.schema_fingerprint,
            self.policy.fingerprint(),
            force_empty,
        ))
    }

    fn build_predicate<'a, E: SearchEntity>(
        &self,
        accumulators: IndexMap<ConditionKey<'a>, FieldAccumulator<'a>>,
        group_expr: Option<&str>,
    ) -> Result<PredicateArena, ParamError> {
        let limits = self.policy.limits();
        if accumulators.len() > limits.max_conditions {
            return Err(ParamError::TooComplex("condition count"));
        }

        let mut logical_values = BoundedCounter::new(limits.max_logical_values);
        let mut bind_slots = 0usize;
        let mut root_conditions = Vec::new();
        let mut grouped_conditions: BTreeMap<&'a str, Vec<Condition>> = BTreeMap::new();
        for (key, accumulator) in accumulators {
            let condition =
                accumulator.finish::<E>(limits.max_values_per_condition, self.policy)?;
            for value in &condition.values {
                logical_values
                    .try_add(value.logical_weight())
                    .map_err(|_| ParamError::TooComplex("logical value count"))?;
            }
            bind_slots += match condition.operator {
                Operator::IsNull
                | Operator::NotNull
                | Operator::Empty
                | Operator::NotEmpty
                | Operator::AlwaysTrue
                | Operator::AlwaysFalse => 0,
                Operator::InList | Operator::NotIn => 1,
                _ => condition.values.len(),
            };
            if bind_slots > limits.max_bind_slots {
                return Err(ParamError::TooComplex("database bind slot count"));
            }
            match key.group {
                Some(group) => grouped_conditions.entry(group).or_default().push(condition),
                None => root_conditions.push(condition),
            }
        }

        root_conditions.sort_by_key(|condition| condition.field);
        for conditions in grouped_conditions.values_mut() {
            conditions.sort_by_key(|condition| condition.field);
        }

        let root = conditions_to_and(root_conditions);
        let predicate = if grouped_conditions.is_empty() && group_expr.is_none() {
            root
        } else {
            let named = grouped_conditions
                .into_iter()
                .map(|(name, conditions)| (name, conditions_to_and(conditions)))
                .collect::<BTreeMap<_, _>>();

            let grouped = match group_expr {
                None => PredicateArena::try_all(named.into_values())?,
                Some(expression) => {
                    if expression.len() > limits.max_group_expr_bytes {
                        return Err(ParamError::TooComplex("gexpr length"));
                    }
                    parse_group_expression(
                        expression,
                        &named,
                        limits.max_group_depth,
                        limits.max_group_nodes,
                    )?
                }
            };

            PredicateArena::try_all([root, grouped])?
        };
        crate::policy::budget::validate_predicate_budget(&predicate, limits)?;
        predicate.partition()?;
        Ok(predicate)
    }
}

pub(crate) fn validate_order_bind_budget<E: SearchEntity>(
    predicate: &PredicateArena,
    order: &[crate::OrderBy],
    limits: &crate::QueryLimits,
) -> Result<(), ParamError> {
    let extra = order
        .iter()
        .filter(|order| E::condition_order(order.field).is_some())
        .count();
    let binds = predicate
        .nodes()
        .iter()
        .filter_map(|node| match node {
            crate::PredicateNode::Condition(condition) => {
                Some(crate::policy::budget::condition_bind_slots(condition))
            }
            _ => None,
        })
        .sum::<usize>();
    if binds.saturating_add(extra) > limits.max_bind_slots {
        return Err(ParamError::TooComplex("database bind slot count"));
    }
    Ok(())
}

fn validate_raw_limits(raw: &RawParams, policy: &QueryPolicy) -> Result<(), ParamError> {
    let limits = policy.limits();
    if raw.raw_bytes() > limits.max_raw_query_bytes {
        return Err(ParamError::QueryTooLong);
    }
    if raw.len() > limits.max_raw_items {
        return Err(ParamError::TooComplex("raw parameter item count"));
    }
    if raw.decoded_bytes() > limits.max_decoded_bytes {
        return Err(ParamError::TooComplex("decoded parameter bytes"));
    }
    if raw.entries().iter().any(|(key, value)| {
        key.len() > limits.max_key_bytes || value.len() > limits.max_value_bytes
    }) {
        return Err(ParamError::TooComplex("parameter key or value length"));
    }
    Ok(())
}

pub(crate) fn validate_entity_names<E: SearchEntity>(
    policy: &QueryPolicy,
) -> Result<(), ParamError> {
    for field in E::META.fields {
        if !is_name(field.public_name) || field.public_name.len() > 64 {
            return Err(ParamError::InvalidName(field.public_name.to_owned()));
        }
        if policy.names().all().contains(&field.public_name) {
            return Err(ParamError::ConflictingParameters(format!(
                "field {} conflicts with a control parameter",
                field.public_name
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
struct Controls<'a> {
    page: Option<&'a str>,
    size: Option<&'a str>,
    offset: Option<&'a str>,
    cursor: Option<&'a str>,
    sort: Option<&'a str>,
    order: Option<&'a str>,
    order_by: Option<&'a str>,
    group_expr: Option<&'a str>,
    only_select: Option<&'a str>,
    select_exclude: Option<&'a str>,
}

impl<'a> Controls<'a> {
    fn capture(
        &mut self,
        policy: &QueryPolicy,
        key: &str,
        value: &'a str,
    ) -> Result<bool, ParamError> {
        let names = policy.names();
        let target = if key == names.page {
            Some(&mut self.page)
        } else if key == names.size {
            Some(&mut self.size)
        } else if key == names.offset {
            Some(&mut self.offset)
        } else if key == names.cursor {
            Some(&mut self.cursor)
        } else if key == names.sort {
            Some(&mut self.sort)
        } else if key == names.order {
            Some(&mut self.order)
        } else if key == names.order_by {
            Some(&mut self.order_by)
        } else if key == names.group_expr {
            Some(&mut self.group_expr)
        } else if key == names.only_select {
            Some(&mut self.only_select)
        } else if key == names.select_exclude {
            Some(&mut self.select_exclude)
        } else {
            None
        };
        let Some(target) = target else {
            return Ok(false);
        };
        if target.is_some() {
            return Err(ParamError::DuplicateParameter(key.to_owned()));
        }
        *target = Some(value);
        Ok(true)
    }
}

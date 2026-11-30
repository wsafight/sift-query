//! Rendering of the predicate arena into a SQL boolean expression.
//!
//! Split out of [`super`] so that the operator table and the tree walk stay
//! readable; the surrounding query assembly lives in the parent module.

use std::fmt::Write;

use sift_query_core::{
    Condition, NodeId, Operator, PredicateArena, PredicateNode, ScalarValue, TypedList,
};

use super::RenderState;
use super::types::supports_array;
use crate::RenderError;

fn write_condition(
    meta: &'static sift_query_core::EntityMeta,
    condition: &Condition,
    state: &mut RenderState,
    out: &mut String,
) -> Result<(), RenderError> {
    let field = meta
        .field(condition.field)
        .ok_or(RenderError::UnknownField(condition.field.0))?;
    let column = field.column;
    let one = || {
        condition.values.first().cloned().ok_or_else(|| {
            RenderError::InvalidCondition(format!("{} needs one value", field.public_name))
        })
    };
    let mut binary = |operator: &str, state: &mut RenderState| -> Result<(), RenderError> {
        out.push_str(column);
        out.push(' ');
        out.push_str(operator);
        out.push(' ');
        state.write_bind(one()?, out);
        Ok(())
    };
    match condition.operator {
        Operator::Eq if condition.ignore_case => {
            out.push_str("lower(");
            out.push_str(column);
            out.push_str(") = lower(");
            state.write_bind(one()?, out);
            out.push(')');
            Ok(())
        }
        Operator::Ne if condition.ignore_case => {
            out.push_str("lower(");
            out.push_str(column);
            out.push_str(") <> lower(");
            state.write_bind(one()?, out);
            out.push(')');
            Ok(())
        }
        Operator::Eq => binary("=", state),
        Operator::Ne => binary("<>", state),
        Operator::Gt => binary(">", state),
        Operator::Ge => binary(">=", state),
        Operator::Lt => binary("<", state),
        Operator::Le => binary("<=", state),
        Operator::Between => {
            if condition.values.len() != 2 {
                return Err(RenderError::InvalidCondition(format!(
                    "{} needs two values",
                    field.public_name
                )));
            }
            out.push_str(column);
            out.push_str(" BETWEEN ");
            state.write_bind(condition.values[0].clone(), out);
            out.push_str(" AND ");
            state.write_bind(condition.values[1].clone(), out);
            Ok(())
        }
        Operator::NotBetween => {
            if condition.values.len() != 2 {
                return Err(RenderError::InvalidCondition(format!(
                    "{} needs two values",
                    field.public_name
                )));
            }
            out.push_str(column);
            out.push_str(" NOT BETWEEN ");
            state.write_bind(condition.values[0].clone(), out);
            out.push_str(" AND ");
            state.write_bind(condition.values[1].clone(), out);
            Ok(())
        }
        Operator::InList | Operator::NotIn => {
            if !supports_array(field.value_type) {
                return Err(RenderError::UnsupportedBindType(format!(
                    "{:?}[]",
                    field.value_type
                )));
            }
            let list = TypedList::new(field.value_type, condition.values.clone())
                .map_err(|error| RenderError::InvalidCondition(error.to_string()))?;
            out.push_str(column);
            if condition.operator == Operator::InList {
                out.push_str(" = ANY(");
            } else {
                out.push_str(" <> ALL(");
            }
            state.write_bind_array(list, out);
            out.push(')');
            Ok(())
        }
        Operator::IsNull => {
            out.push_str(column);
            out.push_str(" IS NULL");
            Ok(())
        }
        Operator::NotNull => {
            out.push_str(column);
            out.push_str(" IS NOT NULL");
            Ok(())
        }
        Operator::Empty => {
            write!(out, "({column} IS NULL OR {column} = '')")
                .expect("writing to String cannot fail");
            Ok(())
        }
        Operator::NotEmpty => {
            write!(out, "({column} IS NOT NULL AND {column} <> '')")
                .expect("writing to String cannot fail");
            Ok(())
        }
        Operator::AlwaysTrue => {
            out.push_str("1 = 1");
            Ok(())
        }
        Operator::AlwaysFalse => {
            out.push_str("1 = 0");
            Ok(())
        }
        Operator::Custom(operator) => write_custom_template(
            operator.template(),
            column,
            &condition.values,
            operator.types().is_some(),
            state,
            out,
        ),
        Operator::StartWith | Operator::EndWith | Operator::Contain => {
            let ScalarValue::Text(value) = one()? else {
                return Err(RenderError::InvalidCondition(format!(
                    "{} needs a text value",
                    field.public_name
                )));
            };
            let pattern = like_pattern(&value, condition.operator);
            let operator = if condition.ignore_case {
                " ILIKE "
            } else {
                " LIKE "
            };
            out.push_str(column);
            out.push_str(operator);
            state.write_bind(ScalarValue::Text(pattern), out);
            out.push_str(" ESCAPE '\\'");
            Ok(())
        }
        Operator::NotLike => {
            let ScalarValue::Text(value) = one()? else {
                return Err(RenderError::InvalidCondition(format!(
                    "{} needs a text pattern",
                    field.public_name
                )));
            };
            let operator = if condition.ignore_case {
                " NOT ILIKE "
            } else {
                " NOT LIKE "
            };
            out.push_str(column);
            out.push_str(operator);
            state.write_bind(ScalarValue::Text(value), out);
            Ok(())
        }
        Operator::OrLike => {
            if condition.values.is_empty() {
                return Err(RenderError::InvalidCondition(format!(
                    "{} requires at least one pattern",
                    field.public_name
                )));
            }
            let operator = if condition.ignore_case {
                " ILIKE "
            } else {
                " LIKE "
            };
            out.push('(');
            for (index, value) in condition.values.iter().enumerate() {
                let ScalarValue::Text(value) = value else {
                    return Err(RenderError::InvalidCondition(format!(
                        "{} needs text patterns",
                        field.public_name
                    )));
                };
                if index > 0 {
                    out.push_str(" OR ");
                }
                out.push_str(column);
                out.push_str(operator);
                state.write_bind(ScalarValue::Text(value.clone()), out);
            }
            out.push(')');
            Ok(())
        }
        _ => Err(RenderError::InvalidCondition(
            "operator is not supported by the PostgreSQL renderer".to_owned(),
        )),
    }
}

pub(crate) fn custom_placeholder_indices(template: &str) -> Result<Vec<usize>, RenderError> {
    let mut indices = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        let token = &after_open[..close];
        if let Some(nested_open) = token.find('{') {
            rest = &after_open[nested_open..];
            continue;
        }
        if !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit()) {
            let index = token.parse::<usize>().map_err(|_| {
                RenderError::InvalidCondition(format!("invalid custom placeholder {{{token}}}"))
            })?;
            indices.push(index);
        }
        rest = &after_open[close + 1..];
    }
    Ok(indices)
}

fn write_custom_template(
    template: &str,
    column: &str,
    values: &[ScalarValue],
    cast_binds: bool,
    state: &mut RenderState,
    output: &mut String,
) -> Result<(), RenderError> {
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        output.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            output.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &after_open[..close];
        if let Some(nested_open) = token.find('{') {
            output.push('{');
            output.push_str(&token[..nested_open]);
            rest = &after_open[nested_open..];
            continue;
        }
        if token == "field" {
            output.push_str(column);
        } else if !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit()) {
            let index = token.parse::<usize>().map_err(|_| {
                RenderError::InvalidCondition(format!("invalid custom placeholder {{{token}}}"))
            })?;
            let value = values.get(index).ok_or_else(|| {
                RenderError::InvalidCondition(format!(
                    "custom operator placeholder {{{index}}} out of range"
                ))
            })?;
            state.write_bind(value.clone(), output);
            if cast_binds {
                output.push_str("::");
                output.push_str(super::types::bind_type(value.value_type())?);
            }
        } else {
            output.push('{');
            output.push_str(token);
            output.push('}');
        }
        rest = &after_open[close + 1..];
    }
    output.push_str(rest);
    Ok(())
}

pub(crate) fn like_pattern(input: &str, operator: Operator) -> String {
    let mut output = String::with_capacity(input.len() + 2);
    if matches!(operator, Operator::EndWith | Operator::Contain) {
        output.push('%');
    }
    for character in input.chars() {
        if matches!(character, '%' | '_' | '\\') {
            output.push('\\');
        }
        output.push(character);
    }
    if matches!(operator, Operator::StartWith | Operator::Contain) {
        output.push('%');
    }
    output
}

pub(super) fn render_arena_into(
    meta: &'static sift_query_core::EntityMeta,
    arena: &PredicateArena,
    state: &mut RenderState,
    out: &mut String,
) -> Result<bool, RenderError> {
    let Some(root) = arena.root() else {
        return Ok(false);
    };
    write_node(meta, arena, root, state, out)?;
    Ok(true)
}

fn write_node(
    meta: &'static sift_query_core::EntityMeta,
    arena: &PredicateArena,
    id: NodeId,
    state: &mut RenderState,
    out: &mut String,
) -> Result<(), RenderError> {
    match arena.node(id).ok_or(RenderError::InvalidCondition(
        "predicate node is missing".to_owned(),
    ))? {
        PredicateNode::Condition(condition) => write_condition(meta, condition, state, out),
        PredicateNode::And(children) | PredicateNode::Or(children) => {
            let separator = if matches!(arena.node(id), Some(PredicateNode::And(_))) {
                " AND "
            } else {
                " OR "
            };
            out.push('(');
            for (index, child) in children.iter().enumerate() {
                if index > 0 {
                    out.push_str(separator);
                }
                write_node(meta, arena, *child, state, out)?;
            }
            out.push(')');
            Ok(())
        }
    }
}

//! Shared value-free SQL template shape keys and predicate arena selectors.
//!
//! Used by both the portable (`MySQL`/`SQLite`) template cache and the
//! PostgreSQL template cache so structural cache identity cannot drift across
//! backends.

use std::any::TypeId;
use std::hash::Hash;

use sift_query_core::{
    AggregateFn, CursorValue, EntityMeta, FieldId, NodeId, Operator, OrderBy, PagingMode,
    PredicateArena, PredicateNode, QueryPlan, ScalarValue, SearchEntity, SearchOptions, ValueType,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeShape {
    Root(Option<NodeId>),
    Condition(NodeId, FieldId, Operator, bool, usize, bool),
    And(NodeId, usize),
    Or(NodeId, usize),
}

/// Full structural identity for one cached SQL template.
///
/// `Tag` carries backend-specific statement discriminants (e.g. dialect +
/// statement kind). Metadata is `'static`; its address and Rust [`TypeId`]
/// separate handwritten schemas even if they declare identical fingerprints.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TemplateShapeKey<Tag: Copy + Eq + Hash> {
    tag: Tag,
    entity: TypeId,
    meta: usize,
    seed: u64,
    target: u8,
    distinct: bool,
    projection: Vec<FieldId>,
    aliases: Option<Vec<&'static str>>,
    order: Vec<OrderBy>,
    paging: u8,
    cursor: Option<Vec<bool>>,
    predicates: [Vec<NodeShape>; 4],
    summaries: Vec<(FieldId, AggregateFn, ValueType)>,
}

impl<Tag: Copy + Eq + Hash> TemplateShapeKey<Tag> {
    /// Builds a value-free template key for `plan`.
    ///
    /// Set `fixed_in_list_arity` to `true` for dialects that expand `IN (?, ?)`
    /// placeholders per list item (`MySQL`/`SQLite`), or `false` for backends
    /// that bind `IN` lists as a single array parameter (`PostgreSQL`).
    pub fn build<E: SearchEntity>(
        tag: Tag,
        plan: &QueryPlan<E>,
        options: Option<&SearchOptions<E>>,
        fixed_in_list_arity: bool,
    ) -> Result<Self, &'static str> {
        let (paging, cursor) = match &plan.paging.mode {
            PagingMode::Page { .. } => (0, None),
            PagingMode::Offset => (1, None),
            PagingMode::Cursor(None) => (2, None),
            PagingMode::Cursor(Some(cursor)) => (
                if cursor.is_backward() { 4 } else { 3 },
                Some(
                    cursor
                        .values()
                        .iter()
                        .map(|value| matches!(value, CursorValue::Null))
                        .collect(),
                ),
            ),
        };
        let summaries = options.map_or_else(Vec::new, |opts| {
            opts.requests()
                .iter()
                .map(|request| (request.field, request.function, request.input_type))
                .collect()
        });
        Ok(Self {
            tag,
            entity: TypeId::of::<E>(),
            meta: std::ptr::from_ref::<EntityMeta>(plan.meta) as usize,
            seed: plan.shape_fingerprint_seed(),
            target: plan.target as u8,
            distinct: plan.distinct,
            projection: plan.projection.clone(),
            aliases: plan.projection_aliases.clone(),
            order: plan.order.clone(),
            paging,
            cursor,
            predicates: [
                arena_shape(&plan.server_predicate, fixed_in_list_arity)?,
                arena_shape(&plan.row_predicate, fixed_in_list_arity)?,
                arena_shape(&plan.server_group_predicate, fixed_in_list_arity)?,
                arena_shape(&plan.group_predicate, fixed_in_list_arity)?,
            ],
            summaries,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub enum TemplateArena {
    ServerRow,
    UserRow,
    ServerGroup,
    UserGroup,
}

impl TemplateArena {
    #[must_use]
    pub fn get<E: SearchEntity>(self, plan: &QueryPlan<E>) -> &PredicateArena {
        match self {
            Self::ServerRow => &plan.server_predicate,
            Self::UserRow => &plan.row_predicate,
            Self::ServerGroup => &plan.server_group_predicate,
            Self::UserGroup => &plan.group_predicate,
        }
    }
}

fn arena_shape(
    arena: &PredicateArena,
    fixed_in_list_arity: bool,
) -> Result<Vec<NodeShape>, &'static str> {
    let Some(root) = arena.root() else {
        return Ok(Vec::new());
    };
    let mut shape = Vec::with_capacity(arena.nodes().len() + 1);
    shape.push(NodeShape::Root(Some(root)));
    shape_node(arena, root, fixed_in_list_arity, &mut shape)?;
    Ok(shape)
}

fn shape_node(
    arena: &PredicateArena,
    id: NodeId,
    fixed_in_list_arity: bool,
    output: &mut Vec<NodeShape>,
) -> Result<(), &'static str> {
    match arena.node(id).ok_or("predicate node is missing")? {
        PredicateNode::Condition(condition) => output.push(NodeShape::Condition(
            id,
            condition.field,
            condition.operator,
            condition.ignore_case,
            if !fixed_in_list_arity
                && matches!(condition.operator, Operator::InList | Operator::NotIn)
            {
                0
            } else {
                condition.values.len()
            },
            !matches!(
                condition.operator,
                Operator::StartWith
                    | Operator::EndWith
                    | Operator::Contain
                    | Operator::NotLike
                    | Operator::OrLike
            ) || condition
                .values
                .iter()
                .all(|value| matches!(value, ScalarValue::Text(_))),
        )),
        PredicateNode::And(children) => {
            output.push(NodeShape::And(id, children.len()));
            for child in children {
                shape_node(arena, *child, fixed_in_list_arity, output)?;
            }
        }
        PredicateNode::Or(children) => {
            output.push(NodeShape::Or(id, children.len()));
            for child in children {
                shape_node(arena, *child, fixed_in_list_arity, output)?;
            }
        }
    }
    Ok(())
}

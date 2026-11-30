//! Value-free template identity and instructions for rebuilding current binds.

use std::sync::Arc;

use sift_query_core::{
    CursorValue, FieldId, NodeId, Operator, PagingMode, PredicateArena, PredicateNode, QueryPlan,
    ScalarValue, SearchEntity, SearchOptions, TypedList,
};
use sift_query_sqlx_common::template_shape::{TemplateArena as Arena, TemplateShapeKey};

use crate::{PgBindValue, PgRenderer, QueryShapeId, RenderError, RenderedPgQuery};

#[derive(Debug)]
pub(crate) enum RenderRequest<'a, E: SearchEntity> {
    List,
    Window,
    Cluster(Option<&'a SearchOptions<E>>),
    Sum(FieldId),
}

impl<E: SearchEntity> Copy for RenderRequest<'_, E> {}
impl<E: SearchEntity> Clone for RenderRequest<'_, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E: SearchEntity> RenderRequest<'_, E> {
    pub(crate) fn render(
        &self,
        renderer: &PgRenderer,
        plan: &QueryPlan<E>,
    ) -> Result<RenderedPgQuery, RenderError> {
        match self {
            Self::List => renderer.render_list(plan),
            Self::Window => renderer.render_window_list(plan),
            Self::Cluster(options) => renderer.render_cluster(plan, *options),
            Self::Sum(field) => renderer.render_sum(plan, *field),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Statement {
    List,
    Window,
    Cluster,
    Sum(FieldId),
}

/// Full equality, rather than a 64-bit fingerprint alone, determines a hit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct TemplateKey(TemplateShapeKey<Statement>);

impl TemplateKey {
    pub(super) fn new<E: SearchEntity>(
        plan: &QueryPlan<E>,
        request: &RenderRequest<'_, E>,
    ) -> Result<Self, RenderError> {
        let (statement, options) = match request {
            RenderRequest::List => (Statement::List, None),
            RenderRequest::Window => (Statement::Window, None),
            RenderRequest::Cluster(options) => (Statement::Cluster, *options),
            RenderRequest::Sum(field) => (Statement::Sum(*field), None),
        };
        TemplateShapeKey::build(statement, plan, options, false)
            .map(Self)
            .map_err(|reason| RenderError::InvalidCondition(reason.to_owned()))
    }
}

#[derive(Debug)]
enum BindStep {
    Value(Arena, NodeId, usize),
    Array(Arena, NodeId),
    Like(Arena, NodeId, Operator),
    Cursor(usize),
    OrderInput(FieldId),
    Limit,
    Offset,
}

#[derive(Debug)]
pub(super) struct Template {
    sql: Arc<str>,
    shape_id: QueryShapeId,
    steps: Vec<BindStep>,
}

impl Template {
    pub(super) fn new<E: SearchEntity>(
        plan: &QueryPlan<E>,
        request: &RenderRequest<'_, E>,
        rendered: &RenderedPgQuery,
    ) -> Result<Self, RenderError> {
        let mut steps = Vec::with_capacity(rendered.binds.len());
        for arena in [Arena::ServerRow, Arena::UserRow] {
            arena_steps(plan, arena, &mut steps)?;
        }
        if matches!(request, RenderRequest::List)
            && let PagingMode::Cursor(Some(cursor)) = &plan.paging.mode
        {
            // Preserve the renderer's exact placeholder order, including
            // equality slots in cursor alternatives which simplify away.
            for index in 0..plan.order.len() {
                if matches!(
                    (plan.order[index].nulls, cursor.values().get(index)),
                    (sift_query_core::NullOrder::Last, Some(CursorValue::Null))
                ) {
                    continue;
                }
                for (previous, value) in cursor.values().iter().take(index).enumerate() {
                    if matches!(value, CursorValue::Scalar(_)) {
                        steps.push(BindStep::Cursor(previous));
                    }
                }
                if matches!(cursor.values().get(index), Some(CursorValue::Scalar(_))) {
                    steps.push(BindStep::Cursor(index));
                }
            }
        }
        if !matches!(request, RenderRequest::Window)
            && (matches!(request, RenderRequest::List) || plan.distinct || plan.meta.is_grouped())
        {
            for arena in [Arena::ServerGroup, Arena::UserGroup] {
                arena_steps(plan, arena, &mut steps)?;
            }
        }
        if matches!(request, RenderRequest::List | RenderRequest::Window) {
            for order in &plan.order {
                if E::condition_order(order.field).is_some() {
                    steps.push(BindStep::OrderInput(order.field));
                }
            }
            steps.push(BindStep::Limit);
            if !matches!(plan.paging.mode, PagingMode::Cursor(_)) {
                steps.push(BindStep::Offset);
            }
        }
        if steps.len() != rendered.binds.len() {
            return Err(RenderError::InvalidCondition(
                "template bind layout does not match renderer".to_owned(),
            ));
        }
        Ok(Self {
            sql: Arc::clone(&rendered.sql),
            shape_id: rendered.shape_id,
            steps,
        })
    }

    pub(super) fn bind<E: SearchEntity>(
        &self,
        plan: &QueryPlan<E>,
    ) -> Result<RenderedPgQuery, RenderError> {
        let mut binds = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            let bind = match *step {
                BindStep::OrderInput(field) => PgBindValue::Scalar(
                    plan.condition_order_value(field)
                        .map_err(|error| RenderError::InvalidCondition(error.to_string()))?
                        .ok_or_else(missing_node)?
                        .clone(),
                ),
                BindStep::Limit => {
                    PgBindValue::Scalar(ScalarValue::I64(i64::from(plan.paging.size)))
                }
                BindStep::Offset => PgBindValue::Scalar(ScalarValue::I64(
                    i64::try_from(plan.paging.offset)
                        .map_err(|_| RenderError::InvalidCondition("offset overflow".to_owned()))?,
                )),
                BindStep::Cursor(index) => {
                    let PagingMode::Cursor(Some(cursor)) = &plan.paging.mode else {
                        return Err(missing_node());
                    };
                    let Some(CursorValue::Scalar(value)) = cursor.values().get(index) else {
                        return Err(missing_node());
                    };
                    PgBindValue::Scalar(value.clone())
                }
                BindStep::Value(arena, id, index) => PgBindValue::Scalar(
                    condition(plan, arena, id)?
                        .values
                        .get(index)
                        .ok_or_else(missing_node)?
                        .clone(),
                ),
                BindStep::Array(arena, id) => {
                    let condition = condition(plan, arena, id)?;
                    let field = plan
                        .meta
                        .field(condition.field)
                        .ok_or(RenderError::UnknownField(condition.field.0))?;
                    let list = TypedList::new(field.value_type, condition.values.clone())
                        .map_err(|error| RenderError::InvalidCondition(error.to_string()))?;
                    PgBindValue::Array(list)
                }
                BindStep::Like(arena, id, operator) => {
                    let condition = condition(plan, arena, id)?;
                    let Some(ScalarValue::Text(value)) = condition.values.first() else {
                        return Err(RenderError::InvalidCondition(
                            "LIKE template needs text".to_owned(),
                        ));
                    };
                    PgBindValue::Scalar(ScalarValue::Text(
                        crate::renderer::predicate::like_pattern(value, operator),
                    ))
                }
            };
            binds.push(bind);
        }
        Ok(RenderedPgQuery {
            sql: Arc::clone(&self.sql),
            shape_id: self.shape_id,
            binds,
        })
    }
}

fn condition<E: SearchEntity>(
    plan: &QueryPlan<E>,
    arena: Arena,
    id: NodeId,
) -> Result<&sift_query_core::Condition, RenderError> {
    let Some(PredicateNode::Condition(condition)) = arena.get(plan).node(id) else {
        return Err(missing_node());
    };
    Ok(condition)
}

fn arena_steps<E: SearchEntity>(
    plan: &QueryPlan<E>,
    arena: Arena,
    output: &mut Vec<BindStep>,
) -> Result<(), RenderError> {
    if let Some(root) = arena.get(plan).root() {
        node_steps(arena.get(plan), arena, root, output)?;
    }
    Ok(())
}

fn node_steps(
    arena: &PredicateArena,
    source: Arena,
    id: NodeId,
    output: &mut Vec<BindStep>,
) -> Result<(), RenderError> {
    match arena.node(id).ok_or_else(missing_node)? {
        PredicateNode::Condition(condition) => match condition.operator {
            Operator::InList | Operator::NotIn => output.push(BindStep::Array(source, id)),
            Operator::StartWith | Operator::EndWith | Operator::Contain => {
                output.push(BindStep::Like(source, id, condition.operator));
            }
            Operator::IsNull
            | Operator::NotNull
            | Operator::Empty
            | Operator::NotEmpty
            | Operator::AlwaysTrue
            | Operator::AlwaysFalse => {}
            Operator::OrLike | Operator::Between | Operator::NotBetween => {
                for index in 0..condition.values.len() {
                    output.push(BindStep::Value(source, id, index));
                }
            }
            Operator::Custom(operator) => {
                for index in
                    crate::renderer::predicate::custom_placeholder_indices(operator.template())?
                {
                    output.push(BindStep::Value(source, id, index));
                }
            }
            _ => output.push(BindStep::Value(source, id, 0)),
        },
        PredicateNode::And(children) | PredicateNode::Or(children) => {
            for child in children {
                node_steps(arena, source, *child, output)?;
            }
        }
    }
    Ok(())
}

fn missing_node() -> RenderError {
    RenderError::InvalidCondition("template predicate or bind value is missing".to_owned())
}

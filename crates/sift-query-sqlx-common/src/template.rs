//! Value-free SQL template caching for the portable renderer.
//!
//! A cache entry contains SQL text and instructions for rebuilding bind
//! values from the current query plan. Request values are never retained in
//! the cache.

use std::sync::{Arc, OnceLock, RwLock};

use sift_query_algorithm::BoundedLruMap;
use sift_query_core::{
    CursorValue, FieldId, NodeId, Operator, PagingMode, PredicateArena, PredicateNode, QueryPlan,
    ScalarValue, SearchEntity, SearchOptions,
};

use crate::renderer::like_pattern;
use crate::template_shape::{TemplateArena as Arena, TemplateShapeKey};
use crate::{Dialect, RenderError, RenderedQuery, Renderer};

#[derive(Debug)]
pub(super) enum RenderRequest<'a, E: SearchEntity> {
    List,
    Window,
    Count,
    Cluster(Option<&'a SearchOptions<E>>),
    Sum(FieldId),
}

impl<E: SearchEntity> Copy for RenderRequest<'_, E> {}
impl<E: SearchEntity> Clone for RenderRequest<'_, E> {
    fn clone(&self) -> Self {
        *self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Statement {
    List,
    Window,
    Count,
    Cluster,
    Sum(FieldId),
}

type TemplateKey = TemplateShapeKey<(Dialect, Statement)>;

fn build_template_key<E: SearchEntity>(
    dialect: Dialect,
    plan: &QueryPlan<E>,
    request: &RenderRequest<'_, E>,
) -> Result<TemplateKey, RenderError> {
    let (statement, options) = match request {
        RenderRequest::List => (Statement::List, None),
        RenderRequest::Window => (Statement::Window, None),
        RenderRequest::Count => (Statement::Count, None),
        RenderRequest::Cluster(options) => (Statement::Cluster, *options),
        RenderRequest::Sum(field) => (Statement::Sum(*field), None),
    };
    TemplateShapeKey::build((dialect, statement), plan, options, true)
        .map_err(|reason| RenderError::InvalidCondition(reason.to_owned()))
}

#[derive(Debug, Clone, Copy)]
enum BindStep {
    Value(Arena, NodeId, usize),
    Array(Arena, NodeId),
    Like(Arena, NodeId, usize, Operator),
    Cursor(usize),
    OrderInput(FieldId),
    Limit,
    Offset,
}

#[derive(Debug)]
struct Template {
    sql: Arc<str>,
    shape_id: u64,
    steps: Vec<BindStep>,
}

impl Template {
    fn new<E: SearchEntity>(
        plan: &QueryPlan<E>,
        request: &RenderRequest<'_, E>,
        rendered: &RenderedQuery,
    ) -> Result<Self, RenderError> {
        let mut steps = Vec::with_capacity(rendered.binds.len());
        arena_steps(plan, Arena::ServerRow, &mut steps)?;
        arena_steps(plan, Arena::UserRow, &mut steps)?;
        if matches!(request, RenderRequest::List)
            && let PagingMode::Cursor(Some(cursor)) = &plan.paging.mode
        {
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
            arena_steps(plan, Arena::ServerGroup, &mut steps)?;
            arena_steps(plan, Arena::UserGroup, &mut steps)?;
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
        let bind_count = steps
            .iter()
            .map(|step| match *step {
                BindStep::Array(arena, id) => arena
                    .get(plan)
                    .node(id)
                    .and_then(|node| match node {
                        PredicateNode::Condition(condition) => Some(condition.values.len()),
                        _ => None,
                    })
                    .unwrap_or(0),
                _ => 1,
            })
            .sum::<usize>();
        if bind_count != rendered.binds.len() {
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

    fn bind<E: SearchEntity>(&self, plan: &QueryPlan<E>) -> Result<RenderedQuery, RenderError> {
        let mut binds = Vec::with_capacity(self.steps.len());
        for step in &self.steps {
            if let BindStep::Array(arena, id) = *step {
                let condition = condition(plan, arena, id)?;
                let field = plan
                    .meta
                    .field(condition.field)
                    .ok_or(RenderError::UnknownField(condition.field.0))?;
                if condition.values.is_empty() {
                    return Err(RenderError::InvalidCondition(
                        "list must not be empty".to_owned(),
                    ));
                }
                if condition
                    .values
                    .iter()
                    .any(|value| value.value_type() != field.value_type)
                {
                    return Err(RenderError::InvalidCondition(
                        "list elements must have one type".to_owned(),
                    ));
                }
                binds.extend(condition.values.iter().cloned());
                continue;
            }
            let value = match *step {
                BindStep::OrderInput(field) => plan
                    .condition_order_value(field)
                    .map_err(|error| RenderError::InvalidCondition(error.to_string()))?
                    .ok_or_else(missing_node)?
                    .clone(),
                BindStep::Limit => ScalarValue::I64(i64::from(plan.paging.size)),
                BindStep::Offset => ScalarValue::I64(
                    i64::try_from(plan.paging.offset)
                        .map_err(|_| RenderError::InvalidCondition("offset overflow".to_owned()))?,
                ),
                BindStep::Cursor(index) => {
                    let PagingMode::Cursor(Some(cursor)) = &plan.paging.mode else {
                        return Err(missing_node());
                    };
                    let Some(CursorValue::Scalar(value)) = cursor.values().get(index) else {
                        return Err(missing_node());
                    };
                    value.clone()
                }
                BindStep::Value(arena, id, index) => condition(plan, arena, id)?
                    .values
                    .get(index)
                    .ok_or_else(missing_node)?
                    .clone(),
                BindStep::Like(arena, id, index, operator) => {
                    let Some(ScalarValue::Text(value)) =
                        condition(plan, arena, id)?.values.get(index)
                    else {
                        return Err(RenderError::InvalidCondition(
                            "LIKE template needs text".to_owned(),
                        ));
                    };
                    ScalarValue::Text(like_pattern(value, operator))
                }
                BindStep::Array(_, _) => unreachable!("array binds are expanded above"),
            };
            binds.push(value);
        }
        Ok(RenderedQuery {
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
            Operator::IsNull
            | Operator::NotNull
            | Operator::Empty
            | Operator::NotEmpty
            | Operator::AlwaysTrue
            | Operator::AlwaysFalse => {}
            Operator::StartWith | Operator::EndWith | Operator::Contain => {
                output.push(BindStep::Like(source, id, 0, condition.operator));
            }
            Operator::NotLike => {
                output.push(BindStep::Value(source, id, 0));
            }
            Operator::InList | Operator::NotIn => output.push(BindStep::Array(source, id)),
            Operator::Custom(operator) => {
                for index in crate::renderer::custom_placeholder_indices(operator.template())? {
                    output.push(BindStep::Value(source, id, index));
                }
            }
            _ => {
                for index in 0..condition.values.len() {
                    output.push(BindStep::Value(source, id, index));
                }
            }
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

#[derive(Debug)]
pub(crate) struct TemplateCache(RwLock<BoundedLruMap<TemplateKey, Arc<Template>>>);

impl TemplateCache {
    pub(crate) fn default_bounded() -> Self {
        Self(RwLock::new(
            BoundedLruMap::new(512).expect("fixed cache capacity"),
        ))
    }

    pub(crate) fn clear(&self) {
        self.0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

fn global_cache() -> &'static TemplateCache {
    static CACHE: OnceLock<TemplateCache> = OnceLock::new();
    CACHE.get_or_init(TemplateCache::default_bounded)
}

pub(super) fn render_cached<E, F>(
    renderer: Renderer,
    plan: &QueryPlan<E>,
    request: RenderRequest<'_, E>,
    render: F,
) -> Result<RenderedQuery, RenderError>
where
    E: SearchEntity,
    F: FnOnce() -> Result<RenderedQuery, RenderError>,
{
    render_cached_in(global_cache(), renderer, plan, request, render)
}

pub(super) fn render_cached_in<E, F>(
    cache: &TemplateCache,
    renderer: Renderer,
    plan: &QueryPlan<E>,
    request: RenderRequest<'_, E>,
    render: F,
) -> Result<RenderedQuery, RenderError>
where
    E: SearchEntity,
    F: FnOnce() -> Result<RenderedQuery, RenderError>,
{
    let Ok(key) = build_template_key(renderer.dialect, plan, &request) else {
        return render();
    };
    {
        let state = cache
            .0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(template) = state.touch(&key).cloned() {
            drop(state);
            return template.bind(plan);
        }
    }
    let output = render()?;
    let template = Arc::new(Template::new(plan, &request, &output)?);
    let mut state = cache
        .0
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.peek(&key).is_none() {
        state.insert(key, template);
    }
    Ok(output)
}

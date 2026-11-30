mod operator;

pub use operator::{CustomOperator, Operator, RegisteredOperator};

use crate::{FieldId, ParamError, ScalarValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PredicatePhase {
    Row,
    Group,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub field: FieldId,
    pub operator: Operator,
    pub values: Vec<ScalarValue>,
    pub ignore_case: bool,
    pub phase: PredicatePhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct NodeId(pub u16);

#[derive(Debug, Clone, PartialEq)]
pub enum PredicateNode {
    Condition(Condition),
    And(Vec<NodeId>),
    Or(Vec<NodeId>),
}

/// Compact predicate storage with index-based edges.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PredicateArena {
    nodes: Vec<PredicateNode>,
    root: Option<NodeId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhaseClass {
    None,
    Row,
    Group,
    Mixed,
}

impl PredicateArena {
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_condition(condition: Condition) -> Self {
        let mut arena = Self::default();
        let root = arena.push(PredicateNode::Condition(condition));
        arena.root = Some(root);
        arena
    }

    #[must_use]
    pub fn nodes(&self) -> &[PredicateNode] {
        &self.nodes
    }

    #[must_use]
    pub const fn root(&self) -> Option<NodeId> {
        self.root
    }

    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&PredicateNode> {
        self.nodes.get(usize::from(id.0))
    }

    /// Computes a deterministic 64-bit fingerprint of this predicate tree,
    /// including field IDs, operators, values, case sensitivity, and boolean
    /// structure. Used to bind signed cursors to the originating filter.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = sift_query_algorithm::StableHasher64::default();
        hasher.write_delimited("sift-query.predicate.v1");
        match self.root {
            None => hasher.write([0]),
            Some(root) => {
                hasher.write([1]);
                self.hash_node(root, &mut hasher);
            }
        }
        hasher.finish()
    }

    fn hash_node(&self, id: NodeId, hasher: &mut sift_query_algorithm::StableHasher64) {
        let Some(node) = self.node(id) else {
            hasher.write([0]);
            return;
        };
        match node {
            PredicateNode::Condition(condition) => {
                hasher.write([1]);
                hasher.write(condition.field.0.to_be_bytes());
                hasher.write_delimited(condition.operator.short_name());
                hasher.write([u8::from(condition.ignore_case)]);
                hasher.write([match condition.phase {
                    PredicatePhase::Row => 0,
                    PredicatePhase::Group => 1,
                }]);
                hasher.write((condition.values.len() as u64).to_be_bytes());
                for value in &condition.values {
                    hasher.write_delimited(format!("{:?}", value.value_type()));
                    hasher.write_delimited(value.to_external_text());
                }
            }
            PredicateNode::And(children) => {
                hasher.write([2]);
                hasher.write((children.len() as u64).to_be_bytes());
                for child in children {
                    self.hash_node(*child, hasher);
                }
            }
            PredicateNode::Or(children) => {
                hasher.write([3]);
                hasher.write((children.len() as u64).to_be_bytes());
                for child in children {
                    self.hash_node(*child, hasher);
                }
            }
        }
    }

    fn push(&mut self, node: PredicateNode) -> NodeId {
        self.try_push(node).expect("predicate budget exceeds u16")
    }

    fn try_push(&mut self, node: PredicateNode) -> Result<NodeId, ParamError> {
        let id = u16::try_from(self.nodes.len())
            .map_err(|_| ParamError::TooComplex("predicate node count"))?;
        self.nodes.push(node);
        Ok(NodeId(id))
    }
    pub(crate) fn combine_and(arenas: impl IntoIterator<Item = Self>) -> Self {
        Self::try_combine(arenas, true).expect("predicate budget exceeds u16")
    }
    /// Combines independent predicates with AND.
    pub fn all(arenas: impl IntoIterator<Item = Self>) -> Self {
        Self::combine_and(arenas)
    }
    /// Fallibly combines independent predicates with AND.
    pub fn try_all(arenas: impl IntoIterator<Item = Self>) -> Result<Self, ParamError> {
        Self::try_combine(arenas, true)
    }

    fn try_combine(arenas: impl IntoIterator<Item = Self>, and: bool) -> Result<Self, ParamError> {
        let mut output = Self::default();
        let mut roots = Vec::new();
        for arena in arenas {
            let Some(root) = arena.root else {
                if !and {
                    return Ok(Self::default());
                }
                continue;
            };
            let offset = u16::try_from(output.nodes.len())
                .map_err(|_| ParamError::TooComplex("predicate node count"))?;
            for node in arena.nodes {
                output.nodes.push(try_remap_node(node, offset)?);
            }
            let mapped = root
                .0
                .checked_add(offset)
                .ok_or(ParamError::TooComplex("predicate node count"))?;
            roots.push(NodeId(mapped));
        }
        output.root = match roots.len() {
            0 => None,
            1 => roots.first().copied(),
            _ => Some(output.try_push(if and {
                PredicateNode::And(roots)
            } else {
                PredicateNode::Or(roots)
            })?),
        };
        Ok(output)
    }

    pub(crate) fn combine_or(arenas: impl IntoIterator<Item = Self>) -> Self {
        Self::try_combine(arenas, false).expect("predicate budget exceeds u16")
    }

    /// Combines independent predicates with OR.
    pub fn any(arenas: impl IntoIterator<Item = Self>) -> Self {
        Self::combine_or(arenas)
    }

    /// Fallibly combines independent predicates with OR.
    pub fn try_any(arenas: impl IntoIterator<Item = Self>) -> Result<Self, ParamError> {
        Self::try_combine(arenas, false)
    }

    /// Splits an AND-separable tree into WHERE and HAVING trees.
    pub fn partition(&self) -> Result<(Self, Self), ParamError> {
        let Some(root) = self.root else {
            return Ok((Self::default(), Self::default()));
        };
        self.validate_or_phases(root)?;
        let mut row = Self::default();
        let mut group = Self::default();
        row.root = self.copy_phase(root, PredicatePhase::Row, &mut row);
        group.root = self.copy_phase(root, PredicatePhase::Group, &mut group);
        Ok((row, group))
    }

    /// Returns a predicate with conditions on `field` removed.
    ///
    /// This is used by facet self-exclusion. The remaining boolean tree keeps
    /// its original shape; a branch that contains only the excluded field is
    /// treated as an empty branch so the facet can evaluate the rest of the
    /// query without accidentally broadening the server-owned predicates.
    #[must_use]
    pub fn without_field(&self, field: FieldId) -> Self {
        let mut output = Self::default();
        let Some(root) = self.root else {
            return output;
        };
        output.root = self.copy_without_field(root, field, &mut output);
        output
    }

    fn copy_without_field(&self, id: NodeId, field: FieldId, output: &mut Self) -> Option<NodeId> {
        match self.node(id).expect("valid predicate node") {
            PredicateNode::Condition(condition) => (condition.field != field)
                .then(|| output.push(PredicateNode::Condition(condition.clone()))),
            PredicateNode::And(children) => {
                let copied = children
                    .iter()
                    .filter_map(|child| self.copy_without_field(*child, field, output))
                    .collect::<Vec<_>>();
                collapse(output, copied, true)
            }
            PredicateNode::Or(children) => {
                let copied = children
                    .iter()
                    .filter_map(|child| self.copy_without_field(*child, field, output))
                    .collect::<Vec<_>>();
                collapse(output, copied, false)
            }
        }
    }

    fn validate_or_phases(&self, id: NodeId) -> Result<PhaseClass, ParamError> {
        let node = self.node(id).expect("valid predicate node");
        match node {
            PredicateNode::Condition(condition) => Ok(match condition.phase {
                PredicatePhase::Row => PhaseClass::Row,
                PredicatePhase::Group => PhaseClass::Group,
            }),
            PredicateNode::And(children) => {
                let mut class = PhaseClass::None;
                for child in children {
                    class = merge_phase(class, self.validate_or_phases(*child)?);
                }
                Ok(class)
            }
            PredicateNode::Or(children) => {
                let mut class = PhaseClass::None;
                for child in children {
                    let child_class = self.validate_or_phases(*child)?;
                    if child_class == PhaseClass::Mixed {
                        return Err(ParamError::MixedPredicatePhase);
                    }
                    class = merge_phase(class, child_class);
                    if class == PhaseClass::Mixed {
                        return Err(ParamError::MixedPredicatePhase);
                    }
                }
                Ok(class)
            }
        }
    }

    fn copy_phase(&self, id: NodeId, phase: PredicatePhase, output: &mut Self) -> Option<NodeId> {
        match self.node(id).expect("valid predicate node") {
            PredicateNode::Condition(condition) => (condition.phase == phase)
                .then(|| output.push(PredicateNode::Condition(condition.clone()))),
            PredicateNode::And(children) => {
                let copied = children
                    .iter()
                    .filter_map(|child| self.copy_phase(*child, phase, output))
                    .collect::<Vec<_>>();
                collapse(output, copied, true)
            }
            PredicateNode::Or(children) => {
                let copied = children
                    .iter()
                    .filter_map(|child| self.copy_phase(*child, phase, output))
                    .collect::<Vec<_>>();
                collapse(output, copied, false)
            }
        }
    }
}

fn collapse(arena: &mut PredicateArena, children: Vec<NodeId>, and: bool) -> Option<NodeId> {
    match children.len() {
        0 => None,
        1 => children.first().copied(),
        _ => Some(arena.push(if and {
            PredicateNode::And(children)
        } else {
            PredicateNode::Or(children)
        })),
    }
}

fn try_remap_node(node: PredicateNode, offset: u16) -> Result<PredicateNode, ParamError> {
    let remap = |children: Vec<NodeId>| -> Result<Vec<NodeId>, ParamError> {
        children
            .into_iter()
            .map(|id| {
                id.0.checked_add(offset)
                    .map(NodeId)
                    .ok_or(ParamError::TooComplex("predicate node count"))
            })
            .collect()
    };
    Ok(match node {
        PredicateNode::Condition(condition) => PredicateNode::Condition(condition),
        PredicateNode::And(children) => PredicateNode::And(remap(children)?),
        PredicateNode::Or(children) => PredicateNode::Or(remap(children)?),
    })
}

const fn merge_phase(left: PhaseClass, right: PhaseClass) -> PhaseClass {
    match (left, right) {
        (PhaseClass::None, value) | (value, PhaseClass::None) => value,
        (PhaseClass::Row, PhaseClass::Row) => PhaseClass::Row,
        (PhaseClass::Group, PhaseClass::Group) => PhaseClass::Group,
        _ => PhaseClass::Mixed,
    }
}

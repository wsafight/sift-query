use crate::SummaryValue;

/// A page returned by a list query and its optional aggregate metadata.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct Page<T> {
    pub data: Vec<T>,
    pub total_count: i64,
    pub summaries: Vec<SummaryValue>,
    pub next_cursor: Option<String>,
}

impl<T> Page<T> {
    /// Creates a page from its component fields.
    #[must_use]
    pub fn new(
        data: Vec<T>,
        total_count: i64,
        summaries: Vec<SummaryValue>,
        next_cursor: Option<String>,
    ) -> Self {
        Self {
            data,
            total_count,
            summaries,
            next_cursor,
        }
    }

    /// Creates an empty page with the same metadata contract as a successful
    /// zero-row query.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            data: Vec::new(),
            total_count: 0,
            summaries: Vec::new(),
            next_cursor: None,
        }
    }
}

/// A cursor page fetched without executing a count or cluster query.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct CursorPage<T> {
    pub data: Vec<T>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    pub prev_cursor: Option<String>,
    pub has_prev: bool,
}

impl<T> CursorPage<T> {
    /// Creates a cursor page from its forward pagination fields.
    #[must_use]
    pub fn new(data: Vec<T>, next_cursor: Option<String>, has_more: bool) -> Self {
        Self {
            data,
            next_cursor,
            has_more,
            prev_cursor: None,
            has_prev: false,
        }
    }

    /// Attaches backward pagination metadata to this cursor page.
    #[must_use]
    pub fn with_prev(mut self, prev_cursor: Option<String>, has_prev: bool) -> Self {
        self.prev_cursor = prev_cursor;
        self.has_prev = has_prev;
        self
    }

    /// Creates an empty cursor page. An empty page never has a continuation.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            data: Vec::new(),
            next_cursor: None,
            has_more: false,
            prev_cursor: None,
            has_prev: false,
        }
    }
}

use crate::ConfigError;
pub(crate) use sift_query_algorithm::is_ascii_name as is_name;

/// Names of protocol-level control parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParamNames {
    pub page: String,
    pub size: String,
    pub offset: String,
    pub cursor: String,
    pub sort: String,
    pub order: String,
    pub order_by: String,
    pub group_expr: String,
    pub only_select: String,
    pub select_exclude: String,
}

impl Default for ParamNames {
    fn default() -> Self {
        Self {
            page: "page".to_owned(),
            size: "size".to_owned(),
            offset: "offset".to_owned(),
            cursor: "cursor".to_owned(),
            sort: "sort".to_owned(),
            order: "order".to_owned(),
            order_by: "orderBy".to_owned(),
            group_expr: "gexpr".to_owned(),
            only_select: "onlySelect".to_owned(),
            select_exclude: "selectExclude".to_owned(),
        }
    }
}

impl ParamNames {
    /// Builder-style setters keep the struct `#[non_exhaustive]` constructible:
    /// chain them on `Self::default()` instead of using struct literal syntax,
    /// which is unavailable outside the defining crate.
    #[must_use]
    pub fn with_page(self, page: impl Into<String>) -> Self {
        Self {
            page: page.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_size(self, size: impl Into<String>) -> Self {
        Self {
            size: size.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_offset(self, offset: impl Into<String>) -> Self {
        Self {
            offset: offset.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_cursor(self, cursor: impl Into<String>) -> Self {
        Self {
            cursor: cursor.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_sort(self, sort: impl Into<String>) -> Self {
        Self {
            sort: sort.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_order(self, order: impl Into<String>) -> Self {
        Self {
            order: order.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_order_by(self, order_by: impl Into<String>) -> Self {
        Self {
            order_by: order_by.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_group_expr(self, group_expr: impl Into<String>) -> Self {
        Self {
            group_expr: group_expr.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_only_select(self, only_select: impl Into<String>) -> Self {
        Self {
            only_select: only_select.into(),
            ..self
        }
    }

    #[must_use]
    pub fn with_select_exclude(self, select_exclude: impl Into<String>) -> Self {
        Self {
            select_exclude: select_exclude.into(),
            ..self
        }
    }
}

impl ParamNames {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let names = self.all();
        for name in names {
            if !is_name(name) {
                return Err(ConfigError::Invalid(format!(
                    "invalid control parameter name: {name}"
                )));
            }
        }
        for (index, name) in names.iter().enumerate() {
            if names[index + 1..].contains(name) {
                return Err(ConfigError::Invalid(format!(
                    "duplicate control parameter name: {name}"
                )));
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn all(&self) -> [&str; 10] {
        [
            &self.page,
            &self.size,
            &self.offset,
            &self.cursor,
            &self.sort,
            &self.order,
            &self.order_by,
            &self.group_expr,
            &self.only_select,
            &self.select_exclude,
        ]
    }
}

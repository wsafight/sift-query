//! Bounded Google AIP-160 filter parser.
//!
//! Supported subset:
//! - Comparators: `=`, `!=`, `<`, `<=`, `>`, `>=`, `:` (contains)
//! - Logical operators: `AND` (or implicit whitespace conjunction), `OR`,
//!   parenthesized grouping `(...)`, and `NOT` / `-` negation on comparison
//!   restrictions (`=`, `!=`, `<`, `<=`, `>`, `>=`).
//! - Quoted string literals (`"..."` / `'...'`) with `\"`, `\'`, `\\` escapes,
//!   and unquoted scalar literals.
//!
//! All parsed restrictions are translated into [`RawParams`] and validated
//! through [`ParamParser`] so entity field whitelists, operator whitelists,
//! codecs, and complexity budgets apply identically to URL queries.
use crate::{ParamError, ParamParser, QueryPolicy, RawParams, SearchEntity, UserQuery};

pub fn parse<E: SearchEntity>(
    input: &str,
    policy: &QueryPolicy,
) -> Result<UserQuery<E>, ParamError> {
    if input.len() > policy.limits().max_raw_query_bytes {
        return Err(ParamError::TooComplex("AIP-160 input length"));
    }
    if input.trim().is_empty() {
        return ParamParser::new(policy)?
            .parse(&RawParams::from_entries(Vec::new(), policy.limits())?);
    }
    let mut parser = Reader {
        input: input.as_bytes(),
        position: 0,
        count: 0,
        entries: Vec::new(),
        policy,
    };
    let expression = parser.expression(1)?;
    parser.space();
    if parser.position != parser.input.len() {
        return Err(invalid("unexpected trailing syntax"));
    }
    parser
        .entries
        .push((policy.names().group_expr.clone(), expression));
    let raw = RawParams::from_entries(parser.entries, policy.limits())?;
    ParamParser::new(policy)?.parse(&raw)
}

fn invalid(reason: &str) -> ParamError {
    ParamError::InvalidValue {
        field: "aip160".to_owned(),
        reason: reason.to_owned(),
    }
}

struct Reader<'a> {
    input: &'a [u8],
    position: usize,
    count: usize,
    entries: Vec<(String, String)>,
    policy: &'a QueryPolicy,
}

impl Reader<'_> {
    fn space(&mut self) {
        while self
            .input
            .get(self.position)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.position).copied()
    }

    fn take_byte(&mut self, byte: u8) -> bool {
        self.space();
        if self.peek() == Some(byte) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn take_keyword(&mut self, keyword: &str) -> bool {
        self.space();
        let rest = &self.input[self.position..];
        let kw = keyword.as_bytes();
        if !rest.starts_with(kw) {
            return false;
        }
        let after = rest.get(kw.len()).copied();
        let boundary = after.is_none_or(|b| b.is_ascii_whitespace() || b == b'(' || b == b'-');
        if boundary {
            self.position += kw.len();
            true
        } else {
            false
        }
    }

    fn peek_keyword(&self, keyword: &str) -> bool {
        let mut pos = self.position;
        while self.input.get(pos).is_some_and(u8::is_ascii_whitespace) {
            pos += 1;
        }
        let rest = &self.input[pos..];
        let kw = keyword.as_bytes();
        if !rest.starts_with(kw) {
            return false;
        }
        rest.get(kw.len())
            .copied()
            .is_none_or(|b| b.is_ascii_whitespace() || b == b'(' || b == b')' || b == b'-')
    }

    /// `expression := sequence { "OR" sequence }`
    fn expression(&mut self, depth: usize) -> Result<String, ParamError> {
        if depth > self.policy.limits().max_group_depth {
            return Err(ParamError::TooComplex("AIP-160 nesting"));
        }
        let mut branches = vec![self.sequence(depth)?];
        while self.take_keyword("OR") {
            branches.push(self.sequence(depth)?);
        }
        Ok(branches.join("|"))
    }

    /// `sequence := factor { ["AND"] factor }`
    fn sequence(&mut self, depth: usize) -> Result<String, ParamError> {
        let mut factors = vec![self.factor(depth)?];
        loop {
            if self.take_keyword("AND") {
                factors.push(self.factor(depth)?);
                continue;
            }
            self.space();
            match self.peek() {
                None | Some(b')') => break,
                _ if self.peek_keyword("OR") => break,
                _ => factors.push(self.factor(depth)?),
            }
        }
        Ok(factors.join("&"))
    }

    /// `factor := "(" expression ")" | ("NOT" | "-") restriction | restriction`
    fn factor(&mut self, depth: usize) -> Result<String, ParamError> {
        if self.take_byte(b'(') {
            let inner = self.expression(depth + 1)?;
            if !self.take_byte(b')') {
                return Err(invalid("unclosed group"));
            }
            return Ok(format!("({inner})"));
        }
        let negated = self.take_keyword("NOT") || self.take_byte(b'-');
        if negated {
            self.space();
            if self.peek() == Some(b'(') {
                return Err(invalid(
                    "negation of parenthesized groups is not supported in the bounded AIP-160 subset",
                ));
            }
        }
        self.restriction(negated)
    }

    fn restriction(&mut self, negated: bool) -> Result<String, ParamError> {
        self.space();
        let start = self.position;
        while self
            .input
            .get(self.position)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            self.position += 1;
        }
        if start == self.position {
            return Err(invalid("expected public field name"));
        }
        let field = std::str::from_utf8(&self.input[start..self.position])
            .map_err(|_| invalid("invalid field"))?;
        if matches!(field, "AND" | "OR" | "NOT") {
            return Err(invalid("unexpected logical keyword"));
        }
        self.space();
        let (token, op, negated_op) = [
            ("!=", "ne", Some("eq")),
            ("<=", "le", Some("gt")),
            (">=", "ge", Some("lt")),
            ("=", "eq", Some("ne")),
            ("<", "lt", Some("ge")),
            (">", "gt", Some("le")),
            (":", "ct", None),
        ]
        .into_iter()
        .find(|(token, _, _)| self.input[self.position..].starts_with(token.as_bytes()))
        .ok_or_else(|| invalid("expected comparator (=, !=, <, <=, >, >=, :)"))?;
        self.position += token.len();

        let effective_op = if negated {
            negated_op.ok_or_else(|| invalid("negation is not supported for ':' comparator"))?
        } else {
            op
        };

        let value = self.value()?;
        self.count += 1;
        if self.count > self.policy.limits().max_conditions {
            return Err(ParamError::TooComplex("AIP-160 condition count"));
        }
        let group = format!("a{}", self.count);
        let key = format!("{group}.{field}");
        self.entries
            .push((format!("{key}-op"), effective_op.to_owned()));
        self.entries.push((key, value));
        Ok(group)
    }

    fn value(&mut self) -> Result<String, ParamError> {
        self.space();
        let start = self.position;
        let quoted = self.peek().filter(|byte| matches!(byte, b'"' | b'\''));
        let mut bytes = Vec::new();
        if let Some(quote) = quoted {
            self.position += 1;
            let mut closed = false;
            while let Some(byte) = self.input.get(self.position).copied() {
                self.position += 1;
                if byte == quote {
                    closed = true;
                    break;
                }
                if byte == b'\\' {
                    let next = self
                        .input
                        .get(self.position)
                        .copied()
                        .ok_or_else(|| invalid("unclosed escape"))?;
                    if next != quote && next != b'\\' {
                        return Err(invalid("unsupported escape"));
                    }
                    bytes.push(next);
                    self.position += 1;
                } else {
                    bytes.push(byte);
                }
            }
            if !closed {
                return Err(invalid("unclosed quoted value"));
            }
        } else {
            while self
                .input
                .get(self.position)
                .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'(' | b')'))
            {
                self.position += 1;
            }
            bytes.extend_from_slice(&self.input[start..self.position]);
            if bytes.is_empty() {
                return Err(invalid("missing restriction value"));
            }
        }
        String::from_utf8(bytes).map_err(|_| invalid("invalid UTF-8"))
    }
}

//! Declaration validation shared by entity and projection generation.
pub(crate) fn validate_sql_fragment(
    value: &str,
    label: &str,
    span: proc_macro2::Span,
) -> syn::Result<()> {
    if value.trim().is_empty()
        || value.contains(';')
        || value.contains("--")
        || value.contains("/*")
        || value.contains('$')
    {
        Err(syn::Error::new(
            span,
            format!("{label} contains a forbidden SQL token"),
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::validate_sql_fragment;

    fn check(value: &str) -> syn::Result<()> {
        validate_sql_fragment(value, "test", proc_macro2::Span::call_site())
    }

    #[test]
    fn accepts_plain_identifiers() {
        assert!(check("user_name").is_ok());
        assert!(check("u.user_name").is_ok());
        assert!(check("COUNT(*)").is_ok());
    }

    #[test]
    fn accepts_whitespace_padded_sql() {
        assert!(check("  u.active = 1  ").is_ok());
    }

    #[test]
    fn rejects_empty_and_whitespace_only() {
        assert!(check("").is_err());
        assert!(check("   ").is_err());
        assert!(check("\t\n").is_err());
    }

    #[test]
    fn rejects_semicolon() {
        assert!(check("a; DROP TABLE users").is_err());
        assert!(check("a;b").is_err());
    }

    #[test]
    fn rejects_line_comments() {
        assert!(check("a -- comment").is_err());
    }

    #[test]
    fn rejects_block_comment_open() {
        assert!(check("a /* comment").is_err());
    }

    #[test]
    fn rejects_dollar_sign() {
        assert!(check("a = $1").is_err());
    }

    #[test]
    fn error_message_names_the_label() {
        let error = check("a;b").unwrap_err();
        assert!(error.to_string().contains("test"));
    }
}

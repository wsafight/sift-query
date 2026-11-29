use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::ParseStream;
use syn::{LitBool, LitStr, Token};

pub(crate) fn parse_string(input: ParseStream<'_>) -> syn::Result<String> {
    Ok(input.parse::<LitStr>()?.value())
}

pub(crate) fn parse_bool_or_flag(input: ParseStream<'_>, flag_value: bool) -> syn::Result<bool> {
    if input.peek(Token![=]) {
        Ok(input
            .parse::<Token![=]>()
            .and_then(|_| input.parse::<LitBool>())?
            .value)
    } else {
        Ok(flag_value)
    }
}

pub(crate) fn option_string_tokens(value: Option<&str>, span: proc_macro2::Span) -> TokenStream2 {
    value.map_or_else(
        || quote!(None),
        |value| {
            let value = LitStr::new(value, span);
            quote!(Some(#value))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{option_string_tokens, parse_bool_or_flag, parse_string};
    use quote::quote;
    use syn::parse::Parser;

    #[test]
    fn parse_string_reads_literal() {
        let result = Parser::parse2(parse_string, quote!("hello_world")).unwrap();
        assert_eq!(result, "hello_world");
    }

    #[test]
    fn parse_string_allows_embedded_sql_text() {
        let result = Parser::parse2(parse_string, quote!("u.name ASC")).unwrap();
        assert_eq!(result, "u.name ASC");
    }

    #[test]
    fn parse_string_rejects_non_string_literals() {
        assert!(Parser::parse2(parse_string, quote!(42)).is_err());
        assert!(Parser::parse2(parse_string, quote!(true)).is_err());
        assert!(Parser::parse2(parse_string, quote!(ident)).is_err());
    }

    #[test]
    fn bool_or_flag_bare_flag_uses_flag_value() {
        let tokens = quote!();
        let result = Parser::parse2(
            |input: syn::parse::ParseStream<'_>| parse_bool_or_flag(input, true),
            tokens.clone(),
        )
        .unwrap();
        assert!(result);
        let result = Parser::parse2(
            |input: syn::parse::ParseStream<'_>| parse_bool_or_flag(input, false),
            tokens,
        )
        .unwrap();
        assert!(!result);
    }

    #[test]
    fn bool_or_flag_explicit_values() {
        let result = Parser::parse2(
            |input: syn::parse::ParseStream<'_>| parse_bool_or_flag(input, true),
            quote!(= false),
        )
        .unwrap();
        assert!(!result);
        let result = Parser::parse2(
            |input: syn::parse::ParseStream<'_>| parse_bool_or_flag(input, false),
            quote!(= true),
        )
        .unwrap();
        assert!(result);
    }

    #[test]
    fn bool_or_flag_rejects_non_bool_literal() {
        assert!(
            Parser::parse2(
                |input: syn::parse::ParseStream<'_>| parse_bool_or_flag(input, true),
                quote!(= "yes"),
            )
            .is_err()
        );
    }

    #[test]
    fn option_string_tokens_none() {
        let tokens = option_string_tokens(None, proc_macro2::Span::call_site());
        assert_eq!(tokens.to_string(), quote!(None).to_string());
    }

    #[test]
    fn option_string_tokens_some() {
        let tokens = option_string_tokens(Some("abc"), proc_macro2::Span::call_site());
        assert_eq!(tokens.to_string(), quote!(Some("abc")).to_string());
    }
}

use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::spanned::Spanned;
use syn::{GenericArgument, PathArguments, Type};

pub(crate) fn value_type_tokens(ty: &Type) -> syn::Result<TokenStream2> {
    let ident = outer_type_ident(ty)
        .ok_or_else(|| syn::Error::new(ty.span(), "unsupported query field type in M1"))?;
    let variant = match ident.as_str() {
        "bool" => quote!(Bool),
        "i32" => quote!(I32),
        "i64" => quote!(I64),
        "f32" => quote!(F32),
        "f64" => quote!(F64),
        "String" => quote!(Text),
        "Decimal" => quote!(Decimal),
        "NaiveDate" => quote!(Date),
        "NaiveTime" => quote!(Time),
        "NaiveDateTime" => quote!(DateTime),
        "DateTime" => quote!(Timestamp),
        "Uuid" => quote!(Uuid),
        "Value" => quote!(Json),
        "Int8Range" | "PgInt8Range" => quote!(Int8Range),
        "IpNet" => quote!(Network),
        "Vec" if is_vec_u8(ty) => quote!(Bytes),
        "Vec"
            if first_type_argument(ty)
                .and_then(|ty| unwrap_query_type(ty).ok())
                .and_then(outer_type_ident)
                .as_deref()
                == Some("i64") =>
        {
            quote!(ArrayI64)
        }
        "Vec"
            if first_type_argument(ty)
                .and_then(|ty| unwrap_query_type(ty).ok())
                .and_then(outer_type_ident)
                .as_deref()
                == Some("String") =>
        {
            quote!(ArrayText)
        }
        _ => {
            return Err(syn::Error::new(
                ty.span(),
                format!("unsupported query field type {ident} in M1"),
            ));
        }
    };
    Ok(quote!(::sift_query::__private::ValueType::#variant))
}

pub(crate) fn unwrap_query_type(ty: &Type) -> syn::Result<&Type> {
    match outer_type_ident(ty).as_deref() {
        Some("Option" | "FilterOnly") => first_type_argument(ty).ok_or_else(|| {
            syn::Error::new(ty.span(), "Option and FilterOnly require one type argument")
        }),
        _ => Ok(ty),
    }
}

fn first_type_argument(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else {
        return None;
    };
    let segment = path.path.segments.last()?;
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return None;
    };
    arguments.args.iter().find_map(|argument| match argument {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

pub(crate) fn outer_type_ident(ty: &Type) -> Option<String> {
    let Type::Path(path) = ty else {
        return None;
    };
    path.path
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
}

fn is_vec_u8(ty: &Type) -> bool {
    first_type_argument(ty)
        .and_then(outer_type_ident)
        .as_deref()
        == Some("u8")
}

#[cfg(test)]
mod tests {
    use super::{outer_type_ident, unwrap_query_type, value_type_tokens};
    use quote::quote;
    use syn::Type;

    fn ty(source: &str) -> Type {
        syn::parse_str(source).expect("valid type syntax")
    }

    fn variant(ty: &Type) -> String {
        value_type_tokens(ty)
            .expect("supported type")
            .to_string()
    }

    #[test]
    fn scalar_types_map_to_matching_variants() {
        let cases = [
            ("bool", "Bool"),
            ("i32", "I32"),
            ("i64", "I64"),
            ("f32", "F32"),
            ("f64", "F64"),
            ("String", "Text"),
            ("Decimal", "Decimal"),
            ("NaiveDate", "Date"),
            ("NaiveTime", "Time"),
            ("NaiveDateTime", "DateTime"),
            ("DateTime", "Timestamp"),
            ("Uuid", "Uuid"),
            ("Value", "Json"),
            ("Int8Range", "Int8Range"),
            ("PgInt8Range", "Int8Range"),
            ("IpNet", "Network"),
        ];
        for (source, expected) in cases {
            let tokens = variant(&ty(source));
            assert!(
                tokens.contains(expected),
                "{source} should map to {expected}, got {tokens}"
            );
        }
    }

    #[test]
    fn vec_u8_maps_to_bytes() {
        assert!(variant(&ty("Vec<u8>")).contains("Bytes"));
    }

    #[test]
    fn vec_i64_maps_to_array_i64() {
        assert!(variant(&ty("Vec<i64>")).contains("ArrayI64"));
    }

    #[test]
    fn vec_string_maps_to_array_text() {
        assert!(variant(&ty("Vec<String>")).contains("ArrayText"));
    }

    #[test]
    fn option_vec_i64_still_maps_to_array_i64() {
        // Nested Vec arguments are unwrapped through Option before inspection.
        assert!(variant(&ty("Vec<Option<i64>>")).contains("ArrayI64"));
    }

    #[test]
    fn unsupported_vecs_are_rejected() {
        assert!(value_type_tokens(&ty("Vec<bool>")).is_err());
        assert!(value_type_tokens(&ty("Vec<f64>")).is_err());
    }

    #[test]
    fn unsupported_types_are_rejected() {
        assert!(value_type_tokens(&ty("u32")).is_err());
        assert!(value_type_tokens(&ty("i16")).is_err());
        assert!(value_type_tokens(&ty("HashMap<String, i64>")).is_err());
    }

    #[test]
    fn option_wrapper_is_not_a_supported_value_type() {
        // Callers are expected to unwrap Option/FilterOnly first.
        assert!(value_type_tokens(&ty("Option<i64>")).is_err());
    }

    #[test]
    fn tokens_reference_private_value_type_path() {
        let expected = quote!(::sift_query::__private::ValueType::I64).to_string();
        assert_eq!(variant(&ty("i64")), expected);
    }

    #[test]
    fn outer_type_ident_reads_last_segment() {
        assert_eq!(outer_type_ident(&ty("i64")).as_deref(), Some("i64"));
        assert_eq!(
            outer_type_ident(&ty("chrono::NaiveDate")).as_deref(),
            Some("NaiveDate")
        );
        assert_eq!(
            outer_type_ident(&ty("std::vec::Vec<u8>")).as_deref(),
            Some("Vec")
        );
    }

    #[test]
    fn outer_type_ident_none_for_non_path_types() {
        let reference: Type = syn::parse_str("&str").unwrap();
        assert_eq!(outer_type_ident(&reference), None);
    }

    #[test]
    fn unwrap_query_type_passes_plain_types_through() {
        let inner = ty("i64");
        let result = unwrap_query_type(&inner).unwrap();
        assert_eq!(outer_type_ident(result).as_deref(), Some("i64"));
    }

    #[test]
    fn unwrap_query_type_strips_option() {
        let inner = ty("Option<i64>");
        let result = unwrap_query_type(&inner).unwrap();
        assert_eq!(quote!(#result).to_string(), quote!(i64).to_string());
    }

    #[test]
    fn unwrap_query_type_strips_filter_only() {
        let inner = ty("FilterOnly<String>");
        let result = unwrap_query_type(&inner).unwrap();
        assert_eq!(quote!(#result).to_string(), quote!(String).to_string());
    }

    #[test]
    fn unwrap_query_type_strips_only_one_level() {
        let inner = ty("Option<Option<i64>>");
        let result = unwrap_query_type(&inner).unwrap();
        assert_eq!(outer_type_ident(result).as_deref(), Some("Option"));
    }

    #[test]
    fn unwrap_query_type_errors_without_type_argument() {
        let inner = ty("Option");
        assert!(unwrap_query_type(&inner).is_err());
    }
}

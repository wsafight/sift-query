//! Compile-time composition of reusable fields and named mapping attributes.
use proc_macro2::TokenStream;
use quote::quote;
use std::collections::BTreeMap;
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Field, Ident, Token, Visibility};

mod keywords {
    syn::custom_keyword!(fields);
    syn::custom_keyword!(mapping);
    syn::custom_keyword!(include);
}

enum Part {
    Field(Box<Field>),
    Include(Ident),
}
struct Entity {
    attrs: Vec<Attribute>,
    visibility: Visibility,
    name: Ident,
    parts: Vec<Part>,
}
pub(crate) struct Declarations {
    fragments: BTreeMap<String, Vec<Part>>,
    mappings: BTreeMap<String, Vec<Attribute>>,
    entities: Vec<Entity>,
}
fn parts(input: ParseStream<'_>) -> syn::Result<Vec<Part>> {
    let mut output = Vec::new();
    while !input.is_empty() {
        if input.peek(keywords::include) {
            input.parse::<keywords::include>()?;
            output.push(Part::Include(input.parse()?));
            input.parse::<Token![;]>()?;
        } else {
            output.push(Part::Field(Box::new(Field::parse_named(input)?)));
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
    }
    Ok(output)
}
impl Parse for Declarations {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut result = Self {
            fragments: BTreeMap::new(),
            mappings: BTreeMap::new(),
            entities: Vec::new(),
        };
        while !input.is_empty() {
            if input.peek(keywords::fields) {
                input.parse::<keywords::fields>()?;
                let name: Ident = input.parse()?;
                let content;
                syn::braced!(content in input);
                if result
                    .fragments
                    .insert(name.to_string(), parts(&content)?)
                    .is_some()
                {
                    return Err(syn::Error::new(name.span(), "duplicate field fragment"));
                }
            } else if input.peek(keywords::mapping) {
                input.parse::<keywords::mapping>()?;
                let name: Ident = input.parse()?;
                let content;
                syn::braced!(content in input);
                let attrs = content.call(Attribute::parse_outer)?;
                if !content.is_empty()
                    || attrs
                        .iter()
                        .any(|attr| !attr.path().is_ident("search_entity"))
                {
                    return Err(syn::Error::new(
                        name.span(),
                        "mapping accepts only search_entity attributes",
                    ));
                }
                if result.mappings.insert(name.to_string(), attrs).is_some() {
                    return Err(syn::Error::new(name.span(), "duplicate named mapping"));
                }
            } else {
                let attrs = input.call(Attribute::parse_outer)?;
                let visibility = input.parse()?;
                input.parse::<Token![struct]>()?;
                let name = input.parse()?;
                let content;
                syn::braced!(content in input);
                result.entities.push(Entity {
                    attrs,
                    visibility,
                    name,
                    parts: parts(&content)?,
                });
            }
        }
        Ok(result)
    }
}

impl Declarations {
    pub(crate) fn expand(&self) -> syn::Result<TokenStream> {
        let mut output = TokenStream::new();
        for entity in &self.entities {
            // Introduce derives before their helper attributes (Rust 1.99).
            let mut attributes = entity
                .attrs
                .iter()
                .filter(|attr| {
                    !attr.path().is_ident("search_mapping")
                        && !attr.path().is_ident("search_entity")
                })
                .cloned()
                .collect::<Vec<_>>();
            for attr in &entity.attrs {
                if attr.path().is_ident("search_mapping") {
                    let name = attr.parse_args::<Ident>()?;
                    attributes.extend(
                        self.mappings
                            .get(&name.to_string())
                            .ok_or_else(|| syn::Error::new(name.span(), "unknown named mapping"))?
                            .clone(),
                    );
                }
            }
            // Explicit entity options follow presets and take precedence.
            attributes.extend(
                entity
                    .attrs
                    .iter()
                    .filter(|attr| attr.path().is_ident("search_entity"))
                    .cloned(),
            );
            let mut fields = Vec::new();
            self.expand_fields(&entity.parts, &mut Vec::new(), &mut fields)?;
            let visibility = &entity.visibility;
            let name = &entity.name;
            output.extend(quote! { #(#attributes)* #visibility struct #name { #(#fields),* } });
        }
        Ok(output)
    }
    fn expand_fields(
        &self,
        parts: &[Part],
        stack: &mut Vec<String>,
        output: &mut Vec<Field>,
    ) -> syn::Result<()> {
        for part in parts {
            match part {
                Part::Field(field) => output.push((**field).clone()),
                Part::Include(name) => {
                    let key = name.to_string();
                    if stack.contains(&key) || stack.len() >= 16 {
                        return Err(syn::Error::new(
                            name.span(),
                            "cyclic or too deep field fragment inclusion",
                        ));
                    }
                    let fields = self
                        .fragments
                        .get(&key)
                        .ok_or_else(|| syn::Error::new(name.span(), "unknown field fragment"))?;
                    stack.push(key);
                    self.expand_fields(fields, stack, output)?;
                    stack.pop();
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Declarations;
    use quote::quote;

    fn parse(tokens: proc_macro2::TokenStream) -> syn::Result<Declarations> {
        syn::parse2(tokens)
    }

    fn expand(tokens: proc_macro2::TokenStream) -> syn::Result<String> {
        parse(tokens)?.expand().map(|tokens| tokens.to_string())
    }

    #[test]
    fn expands_plain_entity_struct() {
        let output = expand(quote!(
            struct User {
                id: i64,
                name: String,
            }
        ))
        .unwrap();
        assert!(output.contains("struct User"));
        assert!(output.contains("id : i64"));
        assert!(output.contains("name : String"));
    }

    #[test]
    fn keeps_entity_attributes_on_output() {
        let output = expand(quote!(
            #[derive(Clone)]
            #[search_entity(from = "users")]
            struct User {
                id: i64,
            }
        ))
        .unwrap();
        assert!(output.contains("derive (Clone)"));
        assert!(output.contains("search_entity"));
    }

    #[test]
    fn fields_fragment_expands_inline() {
        let output = expand(quote!(
            fields common {
                id: i64,
            }
            struct User {
                include common;
                name: String,
            }
        ))
        .unwrap();
        assert!(output.contains("id : i64"));
        assert!(output.contains("name : String"));
    }

    #[test]
    fn fragment_inclusion_preserves_declaration_order() {
        let output = expand(quote!(
            fields common {
                a: i64,
                b: i64,
            }
            struct User {
                z: i64,
                include common;
            }
        ))
        .unwrap();
        let z = output.find("z : i64").unwrap();
        let a = output.find("a : i64").unwrap();
        let b = output.find("b : i64").unwrap();
        assert!(z < a && a < b);
    }

    #[test]
    fn nested_fragment_inclusion_expands_transitively() {
        let output = expand(quote!(
            fields inner {
                inner_field: i64,
            }
            fields outer {
                include inner;
                outer_field: i64,
            }
            struct User {
                include outer;
            }
        ))
        .unwrap();
        assert!(output.contains("inner_field : i64"));
        assert!(output.contains("outer_field : i64"));
    }

    #[test]
    fn unknown_fragment_is_rejected() {
        let error = expand(quote!(
            struct User {
                include missing;
            }
        ))
        .unwrap_err();
        assert!(error.to_string().contains("unknown field fragment"));
    }

    #[test]
    fn cyclic_inclusion_is_rejected() {
        let error = expand(quote!(
            fields a {
                include b;
            }
            fields b {
                include a;
            }
            struct User {
                include a;
            }
        ))
        .unwrap_err();
        assert!(error.to_string().contains("cyclic"));
    }

    #[test]
    fn self_inclusion_is_rejected() {
        let error = expand(quote!(
            fields a {
                include a;
            }
            struct User {
                include a;
            }
        ))
        .unwrap_err();
        assert!(error.to_string().contains("cyclic"));
    }

    #[test]
    fn repeated_fragment_use_is_not_cyclic() {
        // Including the same fragment twice in sequence is legal: the stack
        // is unwound after each inclusion.
        let output = expand(quote!(
            fields common {
                id: i64,
            }
            struct User {
                include common;
                include common;
            }
        ))
        .unwrap();
        assert_eq!(output.matches("id : i64").count(), 2);
    }

    #[test]
    fn duplicate_fragment_names_are_rejected() {
        assert!(
            parse(quote!(
                fields common {
                    id: i64,
                }
                fields common {
                    name: String,
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn duplicate_mapping_names_are_rejected() {
        assert!(
            parse(quote!(
                mapping base {
                    #[search_entity(from = "a")]
                }
                mapping base {
                    #[search_entity(from = "b")]
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn mapping_preset_expands_entity_attributes() {
        let output = expand(quote!(
            mapping base {
                #[search_entity(from = "users")]
            }
            #[search_mapping(base)]
            struct User {
                id: i64,
            }
        ))
        .unwrap();
        assert!(output.contains("search_entity"));
        assert!(!output.contains("search_mapping"));
    }

    #[test]
    fn explicit_entity_attr_follows_preset_attrs() {
        // Explicit options come after preset ones so they take precedence.
        let output = expand(quote!(
            mapping base {
                #[search_entity(from = "users")]
            }
            #[search_mapping(base)]
            #[search_entity(distinct)]
            struct User {
                id: i64,
            }
        ))
        .unwrap();
        let first = output.find("from").unwrap();
        let second = output.rfind("distinct").unwrap();
        assert!(first < second);
    }

    #[test]
    fn unknown_mapping_preset_is_rejected() {
        let error = expand(quote!(
            #[search_mapping(missing)]
            struct User {
                id: i64,
            }
        ))
        .unwrap_err();
        assert!(error.to_string().contains("unknown named mapping"));
    }

    #[test]
    fn mapping_rejects_non_search_entity_attributes() {
        assert!(
            parse(quote!(
                mapping base {
                    #[derive(Clone)]
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn mapping_rejects_trailing_content() {
        assert!(
            parse(quote!(
                mapping base {
                    #[search_entity(from = "users")]
                    extra
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn field_attributes_are_preserved_through_expansion() {
        let output = expand(quote!(
            fields common {
                #[search_field(sortable)]
                id: i64,
            }
            struct User {
                include common;
            }
        ))
        .unwrap();
        assert!(output.contains("search_field"));
        assert!(output.contains("sortable"));
    }

    #[test]
    fn visibility_is_preserved() {
        let output = expand(quote!(
            pub struct User {
                pub id: i64,
            }
        ))
        .unwrap();
        assert!(output.contains("pub struct User"));
        assert!(output.contains("pub id : i64"));
    }

    #[test]
    fn multiple_entities_expand_in_order() {
        let output = expand(quote!(
            struct A {
                a: i64,
            }
            struct B {
                b: i64,
            }
        ))
        .unwrap();
        assert!(output.find("struct A").unwrap() < output.find("struct B").unwrap());
    }

    #[test]
    fn trailing_comma_optional_in_field_list() {
        assert!(
            parse(quote!(
                struct User {
                    id: i64,
                }
            ))
            .is_ok()
        );
    }

    #[test]
    fn deep_non_cyclic_chain_within_depth_limit() {
        // A linear chain of distinct fragments reuses no name, so it is only
        // bounded by the 16-deep stack limit.
        use std::fmt::Write as _;
        let mut source = String::new();
        for index in 0..10 {
            if index < 9 {
                writeln!(source, "fields f{index} {{ include f{}; }}", index + 1).unwrap();
            } else {
                source.push_str("fields f9 { leaf: i64, }\n");
            }
        }
        source.push_str("struct User { include f0; }");
        let tokens: proc_macro2::TokenStream = source.parse().unwrap();
        assert!(expand(tokens).is_ok());
    }

    #[test]
    fn chain_beyond_depth_limit_is_rejected() {
        // 17+ nested distinct fragments exceed the depth cap of 16.
        use std::fmt::Write as _;
        let mut source = String::new();
        for index in 0..20 {
            writeln!(source, "fields f{index} {{ include f{}; }}", index + 1).unwrap();
        }
        source.push_str("fields f20 { leaf: i64, }\n");
        source.push_str("struct User { include f0; }");
        let tokens: proc_macro2::TokenStream = source.parse().unwrap();
        let error = expand(tokens).unwrap_err();
        assert!(error.to_string().contains("too deep"));
    }
}

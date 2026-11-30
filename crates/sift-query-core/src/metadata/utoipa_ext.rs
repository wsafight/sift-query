//! Optional `utoipa` `OpenAPI` 3.1 integration for `SiftQuery` entities.
use crate::{ParamError, QueryPolicy, SearchEntity};
use utoipa::openapi::path::{Operation, Parameter, ParameterBuilder, ParameterIn};
use utoipa::openapi::request_body::{RequestBody, RequestBodyBuilder};
use utoipa::openapi::schema::{ArrayBuilder, ObjectBuilder, SchemaType, Type};
use utoipa::openapi::{ContentBuilder, Required};

/// Builds `utoipa` query [`Parameter`] definitions for all filterable fields,
/// their `-op` operator whitelists, and `SiftQuery` control parameters.
pub fn utoipa_parameters<E: SearchEntity>(
    policy: &QueryPolicy,
) -> Result<Vec<Parameter>, ParamError> {
    policy.validate_operators::<E>()?;
    policy.validate_codecs::<E>()?;
    let mut parameters = Vec::new();
    for field in E::META.fields.iter().filter(|field| field.filterable) {
        let value_schema = ArrayBuilder::new()
            .items(ObjectBuilder::new().schema_type(SchemaType::Type(Type::String)))
            .build();
        parameters.push(
            ParameterBuilder::new()
                .name(field.public_name)
                .parameter_in(ParameterIn::Query)
                .required(Required::False)
                .description(Some(
                    "Repeat values for list operators; structured inputs use a single encoded JSON string.",
                ))
                .schema(Some(value_schema))
                .build(),
        );
        let op_names: Vec<String> = field
            .operators
            .0
            .iter()
            .map(|operator| operator.short_name().to_owned())
            .chain(
                E::custom_operator_names(field.id)
                    .iter()
                    .map(|name| (*name).to_owned()),
            )
            .collect();
        let op_schema = ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::String))
            .enum_values(Some(op_names))
            .build();
        parameters.push(
            ParameterBuilder::new()
                .name(format!("{}-op", field.public_name))
                .parameter_in(ParameterIn::Query)
                .required(Required::False)
                .schema(Some(op_schema))
                .build(),
        );
    }

    let names = policy.names();
    for (name, description) in [
        (&names.page, "One-based page number"),
        (&names.size, "Page size; entity and policy bounds apply"),
        (&names.offset, "Offset; exclusive with page/cursor"),
        (
            &names.cursor,
            "Opaque cursor; empty string starts cursor paging",
        ),
        (
            &names.order_by,
            "Comma separated publicField:asc or publicField:desc",
        ),
        (
            &names.only_select,
            "Comma separated public projection fields",
        ),
        (
            &names.select_exclude,
            "Comma separated excluded projection fields",
        ),
        (
            &names.group_expr,
            "AND (&), OR (|), parentheses; refer to names in group.field parameters",
        ),
    ] {
        let schema = ObjectBuilder::new()
            .schema_type(SchemaType::Type(Type::String))
            .build();
        parameters.push(
            ParameterBuilder::new()
                .name(name)
                .parameter_in(ParameterIn::Query)
                .required(Required::False)
                .description(Some(description))
                .schema(Some(schema))
                .build(),
        );
    }
    Ok(parameters)
}

/// Builds a `utoipa` [`RequestBody`] for `POST` form-urlencoded search endpoints.
pub fn utoipa_request_body<E: SearchEntity>(
    policy: &QueryPolicy,
) -> Result<RequestBody, ParamError> {
    policy.validate_operators::<E>()?;
    policy.validate_codecs::<E>()?;
    let schema = ObjectBuilder::new()
        .schema_type(SchemaType::Type(Type::Object))
        .build();
    let content = ContentBuilder::new().schema(Some(schema)).build();
    Ok(RequestBodyBuilder::new()
        .required(Some(Required::False))
        .content("application/x-www-form-urlencoded", content)
        .build())
}

/// Appends all `SiftQuery` [`Parameter`] entries for `E` onto a `utoipa` [`Operation`].
pub fn apply_to_operation<E: SearchEntity>(
    operation: &mut Operation,
    policy: &QueryPolicy,
) -> Result<(), ParamError> {
    let params = utoipa_parameters::<E>(policy)?;
    let existing = operation.parameters.get_or_insert_with(Vec::new);
    existing.extend(params);
    Ok(())
}

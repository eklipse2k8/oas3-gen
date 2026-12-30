use oas3_gen::generator::ast::{SerdeAsFieldAttr, SerdeAsSeparator, TypeRef};
use rstest::rstest;

use super::convert;

#[rstest]
fn parameters_group_by_location_in_declaration_order() {
  let converted = convert(spec!("converter/operations.json"), config!());

  assert_eq!(
    converted.fields("GetUserPostRequest"),
    [
      "path: GetUserPostRequestPath",
      "query: GetUserPostRequestQuery",
      "header: GetUserPostRequestHeader",
      "cookie: GetUserPostRequestCookie",
    ]
  );
  assert_eq!(
    converted.fields("GetUserPostRequestPath"),
    ["user_id: i64", "post_id: String", "slug: String"]
  );
  assert_eq!(
    converted.fields("GetUserPostRequestQuery"),
    ["page: Option<i64>", "limit: Option<i32>"]
  );
  assert_eq!(
    converted.fields("GetUserPostRequestHeader"),
    ["x_trace: Option<String>"]
  );

  let declared = converted
    .operation("get_user_post")
    .parameters
    .iter()
    .map(|parameter| parameter.name.as_str())
    .collect::<Vec<_>>();
  assert_eq!(
    declared,
    ["user_id", "theme", "x_trace", "post_id", "page", "limit", "slug"]
  );
}

#[rstest]
fn colliding_parameter_names_get_numbered_within_their_location() {
  let converted = convert(spec!("converter/parameters.json"), config!());

  assert_eq!(
    converted.fields("CompareRequestPath"),
    ["r#type: String", "type_2: String"]
  );
  let query = converted.struct_def("CompareRequestQuery");
  assert_eq!(
    query
      .fields
      .iter()
      .map(|field| (field.name.as_str(), field.serde_name()))
      .collect::<Vec<_>>(),
    [
      ("filter_by", "Filter-By"),
      ("filter_by_2", "filter_by"),
      ("filter_by_3", "filterBy"),
      ("foo", "Foo"),
      ("foo_3", "foo"),
      ("foo_2", "foo_2"),
    ]
  );
  assert_eq!(converted.fields("CompareRequestCookie"), ["r#type: Option<String>"]);
}

#[rstest]
fn overridden_parameters_keep_the_route_and_replace_headers_in_any_case() {
  let converted = convert(spec!("converter/parameters.json"), config!());

  for operation in ["compare", "replace"] {
    assert_eq!(
      converted.operation(operation).path.to_axum_path(),
      "/twins/{type}/{type_2}",
      "route of {operation}"
    );
  }
  assert_eq!(
    converted.fields("ReplaceRequestPath"),
    ["type_2: String", "r#type: i32"]
  );
  assert_eq!(
    converted.fields("ReplaceRequestHeader"),
    ["x_trace: Option<String>", "x_twin_id: Option<String>"]
  );
}

#[rstest]
fn parameters_name_only_the_value_enums_they_reference() {
  let converted = convert(spec!("converter/parameter_refs.json"), config!());

  assert_eq!(
    converted.fields("ListThingsRequestQuery"),
    [
      "filter: Option<serde_json::Value>",
      "filter_2: Option<String>",
      "order: Option<SortOrder>",
    ]
  );
  assert_eq!(
    converted.fields("ListThingsRequestHeader"),
    [
      "x_filter: Option<serde_json::Value>",
      "x_mode: Option<String>",
      "x_other: Option<String>",
      "x_order: Option<SortOrder>"
    ]
  );
}

#[rstest]
fn delimited_array_parameters_adapt_each_item_type() {
  let converted = convert(spec!("converter/delimited_parameters.json"), config!());

  let separated = |separator, item: &str, optional| {
    Some(SerdeAsFieldAttr::SeparatedList {
      separator,
      item: TypeRef::new(item),
      optional,
    })
  };
  let attrs = converted
    .struct_def("ListItemsRequestQuery")
    .fields
    .iter()
    .map(|field| field.serde_as_attr.clone())
    .collect::<Vec<_>>();
  assert_eq!(
    attrs,
    [
      separated(SerdeAsSeparator::Comma, "Status", false),
      separated(SerdeAsSeparator::Comma, "i64", true),
      separated(SerdeAsSeparator::Space, "String", true),
      separated(SerdeAsSeparator::Pipe, "Status", true),
    ]
  );
}

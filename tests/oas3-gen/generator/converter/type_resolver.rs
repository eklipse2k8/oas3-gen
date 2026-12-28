use oas3_gen::generator::CollectionTypePolicy;
use rstest::rstest;

use super::{convert, enum_signature, field};

#[rstest]
fn property_schemas_resolve_to_rust_types() {
  let converted = convert(spec!("converter/property_types.json"), config!());
  assert_eq!(
    converted.fields("Holder"),
    [
      "titled: Option<serde_json::Value>",
      "titled_string: Option<String>",
      "float: Option<f32>",
      "null: Option<()>",
      "items_true: Option<Vec<serde_json::Value>>",
      "no_items: Option<Vec<serde_json::Value>>",
      "unique: Option<indexmap::IndexSet<String>>",
      "map: Option<indexmap::IndexMap<String, String>>",
      "map_true: Option<indexmap::IndexMap<String, serde_json::Value>>",
      "map_empty: Option<indexmap::IndexMap<String, serde_json::Value>>",
      "map_false: Option<serde_json::Value>",
      "const_int: Option<i64>",
      "const_float: Option<f64>",
      "const_bool: Option<bool>",
      "const_object: Option<serde_json::Value>",
      "anything: Option<serde_json::Value>",
      "impossible: Option<serde_json::Value>",
      "nested_nullable: Option<Ephemeral>",
      "strings_or_null: Option<Vec<String>>",
      "summary: Option<Summary>",
    ]
  );
}

#[rstest]
fn unhashable_arrays_use_vectors_before_building_helpers() {
  let converted = convert(spec!("postprocess/unique_items.json"), config!());
  let holder = converted.struct_def("Holder");
  for (name, expected) in [
    ("entries", "Option<Vec<Item>>"),
    ("weights", "Option<Vec<f64>>"),
    ("set_of_maps", "Option<Vec<indexmap::IndexMap<String, String>>>"),
    ("set_of_sets", "Option<Vec<indexmap::IndexSet<Color>>>"),
    ("map_of_obj_sets", "Option<indexmap::IndexMap<String, Vec<Item>>>"),
  ] {
    let field = field(holder, name);
    assert_eq!(field.rust_type.to_rust_type(), expected);
    assert_eq!(field.serde_as_attr, None);
  }
}

#[rstest]
fn hashed_collection_policy_emits_std_collections() {
  let converted = convert(
    spec!("converter/property_types.json"),
    config!(collection_types: CollectionTypePolicy::Hashed),
  );
  let collections = converted
    .fields("Holder")
    .into_iter()
    .filter(|field| field.starts_with("unique") || field.starts_with("map"))
    .collect::<Vec<_>>();

  assert_eq!(
    collections,
    [
      "unique: Option<Vec<String>>",
      "map: Option<std::collections::HashMap<String, String>>",
      "map_true: Option<std::collections::HashMap<String, serde_json::Value>>",
      "map_empty: Option<std::collections::HashMap<String, serde_json::Value>>",
      "map_false: Option<serde_json::Value>",
    ]
  );
  assert_eq!(
    field(converted.struct_def("Holder"), "unique").serde_as_attr,
    None,
    "hashed arrays drop the uniqueness check"
  );
}

#[rstest]
fn nullable_and_single_const_components_get_definitions() {
  let converted = convert(spec!("converter/wrapper_components.json"), config!());
  assert_eq!(
    converted.declarations(),
    [
      "struct Pet",
      "type OnlyPet = Pet",
      "type OnlyCount = i64",
      "type MaybePet = Option<Pet>",
      "type MaybeText = Option<String>",
      "type MaybeMaybePet = Option<Pet>",
      "type CycleA = serde_json::Value",
      "type CycleB = serde_json::Value",
      "enum Layout",
      "struct Holder",
    ]
  );
  assert_eq!(enum_signature(converted.enum_def("Layout")), "Layout { Value1 }");
  assert_eq!(
    converted.fields("Holder"),
    [
      "only_pet: Pet",
      "count: i64",
      "pet: Option<Pet>",
      "layout: Option<Layout>"
    ]
  );
}

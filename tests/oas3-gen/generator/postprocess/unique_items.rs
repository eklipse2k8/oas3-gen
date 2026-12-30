use oas3_gen::generator::GenerationTarget;
use rstest::rstest;

use super::GeneratedFile;

#[rstest]
fn unique_items_keep_sets_only_for_hashable_elements() -> anyhow::Result<()> {
  let generated = GeneratedFile::types(spec!("postprocess/unique_items.json"), GenerationTarget::Client)?;

  assert_eq!(
    generated.fields("Holder")?,
    [
      "tags: Option<indexmap::IndexSet<String>>",
      "colors: Option<indexmap::IndexSet<Color>>",
      "shades: Option<indexmap::IndexSet<Shade>>",
      "entries: Option<Vec<Item>>",
      "weights: Option<Vec<f64>>",
      "labels: Option<indexmap::IndexSet<Label>>",
      "measures: Option<Vec<Measure>>",
      "values: Option<indexmap::IndexSet<serde_json::Value>>",
      "nested_items: Option<Vec<Vec<Item>>>",
      "map_of_sets: Option<indexmap::IndexMap<String,indexmap::IndexSet<Color>>>",
      "map_of_obj_sets: Option<indexmap::IndexMap<String,Vec<Item>>>",
      "set_of_maps: Option<Vec<indexmap::IndexMap<String,String>>>",
      "set_of_arrays: Option<indexmap::IndexSet<Vec<String>>>",
      "set_of_nullable: Option<indexmap::IndexSet<Option<String>>>",
      "set_of_sets: Option<Vec<indexmap::IndexSet<Color>>>",
      "map_of_shade_sets: Option<indexmap::IndexMap<String,indexmap::IndexSet<Shade>>>",
    ]
  );
  assert_eq!(
    generated.derives("Shade")?,
    [
      "Debug",
      "Clone",
      "PartialEq",
      "Eq",
      "Hash",
      "Serialize",
      "oas3_gen_support::Default"
    ]
  );
  for name in ["Label", "Code"] {
    let derives = generated.derives(name)?;
    assert!(derives.iter().any(|derive| derive == "Hash"), "{name}: {derives:?}");
  }
  assert!(!generated.derives("Measure")?.iter().any(|derive| derive == "Hash"));
  Ok(())
}

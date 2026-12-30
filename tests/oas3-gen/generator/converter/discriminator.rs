use oas3_gen::generator::ast::DiscriminatedVariant;
use rstest::rstest;
use serde_json::json;

use super::{convert, field};

#[rstest]
#[case::stripped_names_are_unique_and_leave_room_for_the_fallback(
  "Animal",
  "kind",
  &[
    "pet => Dog(Box<AnimalDog>)",
    "wild => Dog2(Box<Dog>)",
    "other => Animal2(Box<AnimalAnimal>)",
    "_ => Animal(Box<AnimalBase>)",
  ][..],
)]
#[case::base_schema_dispatches_in_mapping_order_and_falls_back_to_its_base(
  "Park",
  "@odata.type",
  &[
    "#park.stumpy => Stumpy(Box<Stumpy>)",
    "#park.floof | #park.floof.legacy => Floof(Box<Floof>)",
    "#park.sploot => Sploot(Box<Sploot>)",
    "_ => Park(Box<ParkBase>)",
  ][..],
)]
#[case::any_of_with_mapping_is_tagged_like_one_of(
  "Corgi",
  "type",
  &["pembroke => Pembroke(Pembroke)", "cardigan => Cardigan(Cardigan)"],
)]
#[case::branches_the_mapping_leaves_out_keep_their_own_value_their_name_or_no_tag(
  "Kennel",
  "breed",
  &[
    "husky => Husky(Husky)",
    "beagle => Beagle(Beagle)",
    "mutt => Breed(KennelBreed)",
    "Poodle => Poodle(Poodle)",
    "poodle => Poodle2(Poodle2)",
    "* => String(String)",
  ],
)]
#[case::branches_share_tags_dispatch_on_their_own_or_read_values_without_one(
  "Shelter",
  "breed",
  &[
    "husky => Husky(Husky)",
    "basset | mixed => Hound(Hound)",
    "jack | mixed => Terrier(Terrier)",
    "senior => Rescue(Rescue)",
    "Stray | * => Stray(Stray)",
    "* => Empty(())",
  ],
)]
#[case::a_base_mapped_to_itself_is_only_the_fallback(
  "Pack",
  "rank",
  &["wolf => Wolf(Box<Wolf>)", "pack | _ => Pack(Box<PackBase>)"],
)]
fn discriminator_mapping_builds_a_tagged_enum(
  #[case] name: &str,
  #[case] expected_field: &str,
  #[case] expected_dispatch: &[&str],
) {
  let converted = convert(spec!("converter/discriminator.json"), config!());
  let def = converted.discriminated_enum(name);
  let dispatch = |variant: &DiscriminatedVariant, tags: Vec<String>| {
    format!(
      "{} => {}({})",
      tags.join(" | "),
      variant.variant_name,
      variant.type_name.to_rust_type()
    )
  };
  let tagged = def.variants.iter().map(|variant| {
    let untagged = variant.untagged.then(|| "*".to_string());
    let tags = variant.discriminator_values.iter().cloned();
    dispatch(variant, tags.chain(untagged).collect())
  });
  let fallback = def.fallback.iter().map(|variant| {
    let own = variant.discriminator_values.iter().cloned();
    dispatch(variant, own.chain(["_".to_string()]).collect())
  });

  assert_eq!(def.discriminator_field, expected_field);
  assert_eq!(tagged.chain(fallback).collect::<Vec<_>>(), expected_dispatch);
}

#[rstest]
fn a_tagged_union_defaults_to_a_branch_that_does_not_hold_it() {
  let converted = convert(spec!("converter/discriminator.json"), config!());
  let default = converted.discriminated_enum("Den").default_variant();

  assert_eq!(
    default.map(|variant| variant.variant_name.to_string()).as_deref(),
    Some("Hollow")
  );
}

#[rstest]
fn discriminator_properties_hide_unless_they_carry_choices() {
  let converted = convert(spec!("converter/discriminator.json"), config!());
  let properties = [
    ("Bark", "role"),
    ("Howl", "role"),
    ("ParkBase", "odata_type"),
    ("Stumpy", "odata_type"),
    ("Husky", "breed"),
    ("Poodle2", "breed"),
  ]
  .map(|(owner, name)| {
    let property = field(converted.struct_def(owner), name);
    let visibility = if property.doc_hidden { "#[doc(hidden)] " } else { "" };
    format!("{visibility}{owner}.{name}: {}", property.rust_type.to_rust_type())
  });

  assert_eq!(
    properties,
    [
      "Bark.role: BarkRole",
      "#[doc(hidden)] Howl.role: Option<&'static str>",
      "#[doc(hidden)] ParkBase.odata_type: Option<&'static str>",
      "#[doc(hidden)] Stumpy.odata_type: Option<&'static str>",
      "Husky.breed: String",
      "Poodle2.breed: String",
    ]
  );
  assert_eq!(
    field(converted.struct_def("Stumpy"), "odata_type").default_value,
    Some(json!("#park.stumpy")),
    "an inheriting schema tags itself with its mapping key"
  );
}

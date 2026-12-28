use petstore_client as client;
use petstore_server as server;
use proptest::prelude::*;
use rstest::rstest;
use serde_json::json;

#[rstest]
fn recursive_unions_default_to_a_variant_that_does_not_recurse() -> anyhow::Result<()> {
  assert_eq!(client::Node::default(), client::Node::Leaf);
  assert_eq!(server::Node::default(), server::Node::Leaf);
  let null_node = serde_json::from_value::<client::Wrapper>(json!({ "node": null, "kind": "w" }))?;
  assert_eq!(*null_node.node, client::Node::Leaf);

  let wire = json!({ "node": { "child": { "child": "leaf", "label": "inner" } }, "kind": "w" });
  assert_eq!(
    serde_json::to_value(serde_json::from_value::<client::Wrapper>(wire.clone())?)?,
    wire
  );
  assert_eq!(
    serde_json::to_value(serde_json::from_value::<server::Wrapper>(wire.clone())?)?,
    wire
  );
  Ok(())
}

#[rstest]
#[case::a_tag_one_branch_lists(json!({ "kind": "walk", "distance": 3 }), "Walk(Walk {")]
#[case::a_shared_tag_that_fits_the_first_branch(json!({ "kind": "play", "distance": 3 }), "Walk(Walk {")]
#[case::a_shared_tag_that_fits_the_second_branch(json!({ "kind": "play", "toy": "ball" }), "Fetch(Fetch {")]
#[case::a_constant_without_a_tag(json!("nap"), "Nap")]
#[case::a_numeric_constant(json!(0), "Value0")]
#[case::a_boolean_constant(json!(true), "True")]
fn tagged_unions_read_and_write_every_branch(
  #[case] wire: serde_json::Value,
  #[case] expected: &str,
) -> anyhow::Result<()> {
  let activity = serde_json::from_value::<client::Activity>(wire.clone())?;
  assert!(format!("{activity:?}").starts_with(expected), "{activity:?}");
  assert_eq!(serde_json::to_value(activity)?, wire);
  let served = serde_json::from_value::<server::Activity>(wire.clone())?;
  assert_eq!(serde_json::to_value(served)?, wire);
  if wire.is_number() || wire.is_boolean() {
    assert!(serde_json::from_value::<client::Activity>(json!(wire.to_string())).is_err());
  }
  Ok(())
}

#[rstest]
fn shared_payloads_keep_the_declaring_unions_tag() -> anyhow::Result<()> {
  let guest = json!({ "kind": "guest", "name": "Lucky" });
  let friend = json!({ "kind": "friend", "name": "Lucky" });
  let visit = serde_json::from_value::<client::Visit>(guest.clone())?;
  let outing = serde_json::from_value::<server::Outing>(friend.clone())?;
  assert_eq!(serde_json::to_value(visit)?, guest);
  assert_eq!(serde_json::to_value(outing)?, friend);
  assert!(serde_json::from_value::<client::Visit>(friend).is_err());
  assert!(serde_json::from_value::<server::Outing>(guest).is_err());
  Ok(())
}

#[rstest]
#[case::mapped(json!({ "code": 100, "severity": "mild" }), "Bite(Bite {")]
#[case::left_out_of_the_mapping(json!({ "code": 200, "route": "gate" }), "Escape(Escape {")]
fn integer_tags_select_a_branch(#[case] wire: serde_json::Value, #[case] expected: &str) -> anyhow::Result<()> {
  let incident = serde_json::from_value::<client::Incident>(wire.clone())?;
  assert!(format!("{incident:?}").starts_with(expected), "{incident:?}");
  assert_eq!(serde_json::to_value(incident)?, wire);
  Ok(())
}

proptest! {
  #[test]
  fn text_read_as_a_string_or_number_prints_back_unchanged(
    text in prop_oneof!["[+-]?0{0,2}[0-9]{0,4}(\\.[0-9]{0,3})?", "\\PC{0,8}"],
  ) {
    let read = text.parse::<client::NullableStringOrNumber>().map_err(TestCaseError::fail)?;
    prop_assert_eq!(read.to_string(), text.as_str());
    let tag = text.parse::<client::PetTag>().map_err(TestCaseError::fail)?;
    prop_assert_eq!(tag.to_string(), text);
  }
}

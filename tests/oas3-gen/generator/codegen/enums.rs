use oas3_gen::generator::{CodegenConfig, EnumDeserializePolicy, SchemaScope, TypesMode};
use rstest::rstest;

use super::assert_snippets;

#[rstest]
#[case::listed_values_match_in_any_case(&[
  r#"match s.to_ascii_lowercase().as_str() {
    "active" => Ok(Self::Active),
    "in-progress" => Ok(Self::InProgress),"#,
  r#"s, "active, in-progress""#,
  "impl<'de> serde::Deserialize<'de> for Status {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
      D: serde::Deserializer<'de>,
    {
      let s = String::deserialize(deserializer)?;
      s.parse().map_err(serde::de::Error::custom)
    }
  }",
  r#"if matches!(s.to_ascii_lowercase().as_str(), "auto") => Ok(Self::Auto),"#,
  r#"if s.eq_ignore_ascii_case("true") =>"#,
])]
#[case::unknown_value_catches_unlisted_values(&[
  r#""unknown" => Ok(Self::Unknown), _ => Ok(Self::Unknown),"#,
])]
#[case::mixed_enum_rejects_unlisted_values(&[
  r#"s, "auto, unknown, 1, 0.5, true""#,
  r#"value, "auto, unknown, 1, 0.5, true""#,
])]
#[case::forward_compatible_enum_keeps_unlisted_text(&[
  r#"match value.to_ascii_lowercase().as_str() {
    "italian" => Self::Italian,
    "thai-food" => Self::ThaiFood,
    _ => Self::Other(value),
  }"#,
  "String::deserialize(deserializer).map(Self::from)",
])]
#[case::response_only_enum_carries_no_serde_attributes(&[
  "#[derive(Debug, Clone, PartialEq, Eq, Hash, oas3_gen_support::Default)] pub enum Mood { #[default] Calm, Excited, }",
])]
fn relaxed_enums_parse_case_insensitively(#[case] snippets: &[&str]) -> anyhow::Result<()> {
  let types = generated!(
    "codegen/enums.json",
    TypesMode,
    Types,
    CodegenConfig::builder()
      .schema_scope(SchemaScope::All)
      .enum_deserialize(EnumDeserializePolicy::CaseInsensitive)
      .build()
  )?;
  assert_snippets(&types, snippets);
  Ok(())
}

#[rstest]
#[case::single_value_bool_enum(
  "let value = bool::deserialize(deserializer)?; if value { Ok(Self::True) } else { Err(serde::de::Error::custom("
)]
#[case::enum_listing_unknown(r#"s, "high, low, unknown""#)]
fn strict_enums_reject_unlisted_values(#[case] snippet: &str) -> anyhow::Result<()> {
  let types = generated!(
    "codegen/enums.json",
    TypesMode,
    Types,
    CodegenConfig::builder().schema_scope(SchemaScope::All).build()
  )?;
  assert_snippets(&types, &[snippet]);
  Ok(())
}

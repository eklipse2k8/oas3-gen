use anyhow::Context as _;
use oas3_gen::generator::{CodegenConfig, GenerationTarget};
use rstest::rstest;

use super::{GeneratedFile, tokens};

fn field_attrs(generated: &GeneratedFile, owner: &str, field: &str) -> anyhow::Result<String> {
  let field = generated
    .struct_fields(owner)?
    .iter()
    .find(|candidate| candidate.ident.as_ref().is_some_and(|ident| ident == field))
    .with_context(|| format!("no field {field} on {owner}"))?;
  Ok(field.attrs.iter().map(tokens).collect())
}

#[rstest]
fn helper_constructors_follow_the_fields_they_fill() -> anyhow::Result<()> {
  let generated = GeneratedFile::types(spec!("postprocess/helper_constructors.json"), GenerationTarget::Client)?;

  assert_eq!(
    generated.method_inputs("Outcome"),
    [
      "errors_:Option<String>",
      "items:Vec<Item>",
      "codes:indexmap::IndexSet<Code>"
    ]
  );
  Ok(())
}

#[rstest]
fn request_builders_follow_the_fields_they_fill() -> anyhow::Result<()> {
  let config = CodegenConfig::builder().enable_builders(true).build();
  let generated = GeneratedFile::with_config(spec!("postprocess/validation_rules.json"), config)?;

  let inputs = generated.method_inputs("ErrorsRequest");
  assert!(
    inputs.iter().any(|inputs| inputs.starts_with("errors_:Option<String>")),
    "{inputs:?}"
  );
  Ok(())
}

#[rstest]
fn rules_skip_fields_whose_type_they_cannot_check() -> anyhow::Result<()> {
  let generated = GeneratedFile::types(spec!("postprocess/validation_rules.json"), GenerationTarget::Client)?;

  assert_eq!(
    generated.fields("PaletteHolder")?,
    [
      "palette: Palette",
      "depth: PaletteHolderDepth",
      "mixed_at: jiff::Timestamp",
      "date_min: jiff::civil::Date",
      "datetime_regex: Option<jiff::Timestamp>",
      "uuid_regex: Option<uuid::Uuid>"
    ]
  );
  assert!(
    !generated
      .derives("PaletteHolder")?
      .iter()
      .any(|derive| derive == "validator::Validate")
  );
  assert_eq!(field_attrs(&generated, "PaletteRequest", "body")?, "");
  Ok(())
}

#[rstest]
fn shadowed_field_names_are_renamed_and_still_validated() -> anyhow::Result<()> {
  let generated = GeneratedFile::types(spec!("postprocess/validation_rules.json"), GenerationTarget::Client)?;

  assert_eq!(
    generated.fields("ErrorsHolder")?,
    [
      "errors_: Option<String>",
      "message: Option<String>",
      "entry_: Option<Entry>"
    ]
  );
  assert_eq!(
    field_attrs(&generated, "ErrorsHolder", "entry_")?,
    "#[serde(rename=\"entry\")]#[validate(nested)]"
  );
  Ok(())
}

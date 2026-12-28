pub mod defaults;
pub mod display;
pub mod event_streams;
pub mod multipart;
pub mod response;
pub mod serde_usage;
pub mod unique_items;
pub mod uses;
pub mod validation;

use std::{
  collections::{BTreeMap, BTreeSet},
  iter::successors,
};

use crate::generator::{
  ast::{DefaultAtom, EnumToken, OperationInfo, RustType, TypeRef, constants::HttpHeaderRef},
  converter::{GenerationTarget, cache::SetElements},
  metrics::GenerationWarning,
  postprocess::{
    defaults::FieldDefaultProcessor,
    display::UnionDisplayProcessor,
    event_streams::FrameTypes,
    multipart::MultipartProcessor,
    response::ResponseProcessor,
    serde_usage::SerdeUsage,
    unique_items::resolve_sets,
    uses::{ModuleImports, RustTypeDeduplication},
    validation::{NestedValidationProcessor, rename_shadowed_fields, retain_applicable_rules},
  },
};

#[derive(Debug, Clone, Default)]
pub struct PostprocessOutput {
  pub types: Vec<RustType>,
  pub operations: Vec<OperationInfo>,
  pub header_refs: Vec<HttpHeaderRef>,
  pub uses: BTreeSet<String>,
  pub warnings: Vec<GenerationWarning>,
}

impl PostprocessOutput {
  pub fn new(
    mut types: Vec<RustType>,
    mut operations: Vec<OperationInfo>,
    seed_usage: BTreeMap<EnumToken, (bool, bool)>,
    set_elements: SetElements,
    target: GenerationTarget,
    header_refs: Vec<HttpHeaderRef>,
  ) -> Self {
    resolve_sets(&mut types, set_elements);
    FrameTypes::process(&mut types, &mut operations, target);
    let (types, mut operations) = ResponseProcessor::new(types, operations, target).process();

    let mut types = RustTypeDeduplication::new(types).process();
    let aliases = TypeAliases::new(&types);
    retain_applicable_rules(&mut types, &aliases);
    NestedValidationProcessor::new(&types).process(&mut types);
    SerdeUsage::new(&types, seed_usage, target).apply(&mut types);
    rename_shadowed_fields(&mut types);
    UnionDisplayProcessor::process(&mut types, &aliases);

    let warnings = MultipartProcessor::process(&mut types, &mut operations);
    FieldDefaultProcessor::process(&mut types);
    let uses_output = ModuleImports::new(&types).process();

    Self {
      types,
      operations,
      header_refs,
      uses: uses_output,
      warnings,
    }
  }
}

/// Alias targets shared by field validation and text conversion.
struct TypeAliases(BTreeMap<DefaultAtom, TypeRef>);

impl TypeAliases {
  fn new(types: &[RustType]) -> Self {
    Self(
      types
        .iter()
        .filter_map(|rust_type| match rust_type {
          RustType::TypeAlias(def) => Some((def.name.to_atom(), def.target.clone())),
          _ => None,
        })
        .collect(),
    )
  }

  fn target<'a>(&'a self, type_ref: &'a TypeRef) -> &'a TypeRef {
    successors(Some(type_ref), |target| {
      self.0.get(target.custom_name().filter(|_| !target.is_array)?)
    })
    .take(self.0.len() + 1)
    .last()
    .unwrap_or(type_ref)
  }
}

/// Repeat a pass that only inserts or only removes names until the set stops changing.
fn settled_names(mut names: BTreeSet<DefaultAtom>, step: impl Fn(&mut BTreeSet<DefaultAtom>)) -> BTreeSet<DefaultAtom> {
  loop {
    let before = names.len();
    step(&mut names);
    if names.len() == before {
      return names;
    }
  }
}

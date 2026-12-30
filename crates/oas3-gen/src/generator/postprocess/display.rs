use std::collections::BTreeSet;

use super::{TypeAliases, settled_names};
use crate::generator::ast::{DefaultAtom, EnumDef, RustType, VariantDef};

/// Gives each untagged union whose every variant wraps one text-displayable value a `Display`
/// impl, so a path, header, or cookie typed by the union can be written as text. Aliases of such
/// values, and unions nested in such unions, count as displayable too.
pub struct UnionDisplayProcessor;

impl UnionDisplayProcessor {
  pub(super) fn process(types: &mut [RustType], aliases: &TypeAliases) {
    let text_types = text_type_names(types);
    for rust_type in types {
      let RustType::Enum(def) = rust_type else { continue };
      def.generate_display = text_types.contains(&def.name.to_atom());
      if def.generate_display && !def.is_simple() {
        preserve_numeric_text(&mut def.variants, aliases);
      }
    }
  }
}

fn preserve_numeric_text(variants: &mut [VariantDef], aliases: &TypeAliases) {
  let accepts_any_text = variants
    .iter()
    .filter_map(VariantDef::single_wrapped_type)
    .any(|item| aliases.target(item).is_string_like());
  if accepts_any_text {
    for variant in variants {
      variant.preserve_text = variant
        .single_wrapped_type()
        .is_some_and(|item| aliases.target(item).base_type.is_number());
    }
  }
}

/// Names of the enums and aliases whose values have a `Display` impl. Starts from no name, and
/// adds the types that hold only added ones until no more are added.
fn text_type_names(types: &[RustType]) -> BTreeSet<DefaultAtom> {
  settled_names(BTreeSet::new(), |text_types| {
    for ty in types {
      let displays = match ty {
        RustType::Enum(def) => def.generate_display || every_variant_displays(def, text_types),
        RustType::TypeAlias(alias) => alias.target.is_display_scalar(text_types),
        _ => false,
      };
      if displays {
        text_types.insert(ty.type_name());
      }
    }
  })
}

fn every_variant_displays(def: &EnumDef, text_types: &BTreeSet<DefaultAtom>) -> bool {
  !def.variants.is_empty()
    && def.variants.iter().all(|variant| {
      variant
        .single_wrapped_type()
        .is_some_and(|item| item.is_display_scalar(text_types))
    })
}

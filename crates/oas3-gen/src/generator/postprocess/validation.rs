use std::collections::{BTreeMap, BTreeSet};

use super::TypeAliases;
use crate::generator::{
  ast::{DefaultAtom, EnumMethodKind, FieldDef, FieldNameToken, MethodKind, RustType, ValidationAttribute},
  naming::identifiers::ensure_unique_snake_case_id,
};

/// Remove incompatible rules before propagating nested validation to parent structs.
pub(super) fn retain_applicable_rules(types: &mut [RustType], aliases: &TypeAliases) {
  for ty in types {
    if let RustType::Struct(def) = ty {
      for field in &mut def.fields {
        let target = aliases.target(&field.rust_type);
        field.validation_attrs.retain(|attr| attr.applies_to(target));
      }
    }
  }
}

pub struct NestedValidationProcessor {
  validated_structs: BTreeSet<DefaultAtom>,
}

impl NestedValidationProcessor {
  pub fn new(types: &[RustType]) -> Self {
    let validated_structs = types
      .iter()
      .filter_map(|rt| match rt {
        RustType::Struct(def) if def.has_validation_attrs() => Some(def.name.to_atom()),
        _ => None,
      })
      .collect::<BTreeSet<_>>();

    Self { validated_structs }
  }

  pub fn process(&mut self, types: &mut [RustType]) {
    let mut changed = true;
    while changed {
      changed = false;

      for rust_type in &mut *types {
        let RustType::Struct(def) = rust_type else {
          continue;
        };

        let mut updated_struct = false;
        for field in &mut def.fields {
          let Some(referenced) = field.rust_type.custom_name() else {
            continue;
          };

          if !self.validated_structs.contains(referenced) {
            continue;
          }

          if field.validation_attrs.contains(&ValidationAttribute::Nested) {
            continue;
          }

          field.validation_attrs.push(ValidationAttribute::Nested);
          updated_struct = true;
        }

        if updated_struct && self.validated_structs.insert(def.name.to_atom()) {
          changed = true;
        }
      }
    }
  }
}

/// Avoid shadowing validator bindings and update the helpers that construct these fields.
pub(super) fn rename_shadowed_fields(types: &mut [RustType]) {
  let mut renames = BTreeMap::new();
  for ty in &mut *types {
    let RustType::Struct(def) = ty else { continue };
    if !def.fields.iter().any(shadows_validator_binding) {
      continue;
    }
    let taken = def
      .fields
      .iter()
      .map(|field| field.name.to_string())
      .collect::<BTreeSet<_>>();
    let mut names = BTreeMap::new();
    for field in def.fields.iter_mut().filter(|field| shadows_validator_binding(field)) {
      let unique = ensure_unique_snake_case_id(&format!("{}_", field.name), |id| taken.contains(id));
      let new_name = FieldNameToken::new(unique);
      names.insert(field.name.to_string(), new_name.clone());
      *field = std::mem::take(field).renamed_to(new_name);
    }
    renames.insert(def.name.to_string(), names);
  }
  if renames.is_empty() {
    return;
  }

  for ty in types {
    let methods = match ty {
      RustType::Enum(def) => &mut def.methods,
      RustType::DiscriminatedEnum(def) => &mut def.methods,
      RustType::Struct(def) => {
        for method in &mut def.methods {
          let MethodKind::Builder { fields, nested_structs } = &mut method.kind else {
            continue;
          };
          for nested in nested_structs {
            let Some(names) = renames.get(nested.struct_name.as_str()) else {
              continue;
            };
            for name in &mut nested.field_names {
              if let Some(new) = names.get(name.as_str()) {
                name.clone_from(new);
              }
            }
            for field in &mut *fields {
              if field.owner_field.as_ref() == Some(&nested.field_name)
                && let Some(new) = names.get(field.name.as_str())
              {
                field.name.clone_from(new);
              }
            }
          }
        }
        continue;
      }
      _ => continue,
    };
    for method in methods {
      if let EnumMethodKind::ParameterizedConstructor {
        wrapped_type,
        param_name,
        ..
      } = &mut method.kind
        && let Some(names) = renames.get(&wrapped_type.unboxed_base_type_name())
        && let Some(new) = names.get(param_name)
      {
        *param_name = new.to_string();
      }
    }
  }
}

/// Whether the validator derive's `if let Some(name)` around an optional field shadows a name
/// that the checks inside it use.
fn shadows_validator_binding(field: &FieldDef) -> bool {
  let attrs = &field.validation_attrs;
  field.rust_type.nullable
    && match field.name.as_str() {
      "errors" => !attrs.is_empty(),
      "err" => attrs.iter().any(|attr| *attr != ValidationAttribute::Nested),
      "entry" => attrs.contains(&ValidationAttribute::Nested),
      _ => false,
    }
}

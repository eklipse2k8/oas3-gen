use std::collections::BTreeSet;

use super::settled_names;
use crate::generator::{
  ast::{DefaultAtom, RustPrimitive, RustType},
  converter::cache::SetElements,
};

/// Resolve shared array decisions once all enum payloads and aliases are known.
pub(super) fn resolve_sets(types: &mut [RustType], candidates: SetElements) {
  if candidates.is_empty() {
    return;
  }
  let hashable = hashable_names(types);
  let mut elements = BTreeSet::new();
  for (name, decision) in candidates {
    if *decision.get_or_init(|| hashable.contains(&name)) {
      elements.insert(name);
    }
  }
  let required = settled_names(elements, |names| {
    for ty in &*types {
      if names.contains(&ty.type_name()) {
        names.extend(ty.held_types().filter_map(|item| match item.hashable_leaf()? {
          RustPrimitive::Custom(name) => Some(name.clone()),
          _ => None,
        }));
      }
    }
  });
  for ty in types {
    if let RustType::Enum(def) = ty {
      def.hashable = required.contains(&def.name.to_atom());
    }
  }
}

fn hashable_names(types: &[RustType]) -> BTreeSet<DefaultAtom> {
  let names = types.iter().map(RustType::type_name).collect();
  settled_names(names, |hashable| {
    for ty in types {
      if !matches!(ty, RustType::Enum(_) | RustType::TypeAlias(_))
        || !ty.held_types().all(|item| match item.hashable_leaf() {
          None => false,
          Some(RustPrimitive::Custom(name)) => hashable.contains(name),
          Some(_) => true,
        })
      {
        hashable.remove(&ty.type_name());
      }
    }
  })
}

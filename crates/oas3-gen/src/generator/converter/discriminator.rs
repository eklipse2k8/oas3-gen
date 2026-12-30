use std::{
  borrow::Cow,
  collections::{BTreeMap, BTreeSet},
  iter,
  rc::Rc,
};

use indexmap::IndexMap;
use itertools::Itertools;
use oas3::spec::{Discriminator, ObjectSchema, SchemaType};

use crate::{
  generator::{
    ast::{
      DiscriminatedVariant, Documentation, EnumToken, EnumVariantToken, RustPrimitive, RustType, TypeRef, VariantDef,
    },
    converter::{ConverterContext, union_types::UnionVariantSpec},
    naming::identifiers::{ensure_unique, split_pascal_case, strip_parent_prefix},
    schema_registry::SchemaRegistry,
  },
  utils::{SchemaExt, SchemaResolveExt},
};

/// How a union's discriminator recognizes one branch.
#[derive(Debug, Clone, Default)]
pub struct BranchTags {
  /// The tags that select the branch.
  pub values: Vec<String>,
  /// Whether the branch is tried when no tag selects a branch.
  pub untagged: bool,
  /// Whether the branch lists tags that aren't strings.
  pub scalar: bool,
  /// The JSON scalar of an inline constant branch.
  pub constant: Option<serde_json::Value>,
}

/// What a union branch's own schema says about the discriminator property.
#[derive(Debug, Default)]
struct ListedTags {
  /// The values that the schema allows, or that its own `mapping` lists.
  values: Vec<String>,
  /// Whether the branch is a base or a union, which picks a type of its own.
  dispatches: bool,
  /// Whether the schema is an object, which carries its tag as a property.
  is_object: bool,
  /// Whether the schema declares the property.
  is_declared: bool,
  /// Whether `values` aren't strings.
  scalar: bool,
  /// Whether the property can hold the schema's name.
  admits_name: bool,
}

#[derive(Debug, Clone)]
pub struct DiscriminatorConverter {
  context: Rc<ConverterContext>,
}

impl DiscriminatorConverter {
  /// Creates a new discriminator converter with the given context.
  ///
  /// The context provides access to the schema registry for parent lookups
  /// and the reachability filter for selective variant generation.
  pub fn new(context: Rc<ConverterContext>) -> Self {
    Self { context }
  }

  /// Returns the discriminated parent name if `schema_name` extends a base type
  /// with a discriminator mapping.
  ///
  /// Schemas that are children of a discriminated base type do not generate
  /// standalone Rust types; they become enum variants instead.
  pub fn detect_discriminated_parent(&self, schema_name: &str) -> Option<&str> {
    self.context.graph().parent(schema_name)
  }

  /// Builds a discriminated enum from a base schema that has a discriminator property.
  ///
  /// The discriminator's `propertyName` becomes the serde tag field, and each entry
  /// in the discriminator's `mapping` becomes an enum variant wrapping a boxed type.
  /// A fallback variant is added to capture unknown discriminator values.
  /// The values that map to the base itself belong to it.
  pub fn build_base_discriminated_enum(
    &self,
    name: &str,
    schema: &ObjectSchema,
    fallback_type: &str,
  ) -> anyhow::Result<RustType> {
    let discriminator = schema
      .discriminator
      .as_ref()
      .ok_or_else(|| anyhow::anyhow!("missing discriminator property for schema '{name}'"))?;

    let graph = self.context.graph();
    let enum_name = graph.rust_name(name);
    let mut targets = IndexMap::<_, Vec<_>>::new();
    let mut own = vec![];
    for (tag, target) in SchemaRegistry::mapping_targets(discriminator) {
      if graph.rust_name(&target) == enum_name {
        own.push(tag);
      } else if self
        .context
        .reachable_schemas
        .as_ref()
        .is_none_or(|filter| filter.contains(&target))
      {
        targets.entry(target).or_default().push(tag);
      }
    }
    let fallback_name = split_pascal_case(&enum_name)
      .last()
      .cloned()
      .unwrap_or_else(|| enum_name.clone());
    let mut used = BTreeSet::from([fallback_name.clone()]);
    let mut variants = vec![];
    for (target, tags) in targets {
      let type_name = graph.rust_name(&target);
      let variant_name = ensure_unique(&strip_parent_prefix(&enum_name, &type_name), &used);
      used.insert(variant_name.clone());
      variants.push(
        DiscriminatedVariant::builder()
          .variant_name(EnumVariantToken::new(variant_name))
          .discriminator_values(tags)
          .type_name(TypeRef::new(type_name).with_boxed())
          .build(),
      );
    }
    if self.context.config().sort_enum_variants() {
      variants.sort_by(|a, b| a.variant_name.as_str().cmp(b.variant_name.as_str()));
    }

    let fallback = DiscriminatedVariant::builder()
      .discriminator_values(own)
      .variant_name(EnumVariantToken::new(fallback_name))
      .type_name(TypeRef::new(fallback_type).with_boxed())
      .build();

    Ok(
      RustType::discriminated_enum()
        .name(&EnumToken::from_raw(enum_name))
        .docs(Documentation::from_optional(schema.description.as_ref()))
        .discriminator_field(discriminator.property_name.clone())
        .variants(variants)
        .maybe_fallback(Some(fallback))
        .call(),
    )
  }

  /// Explicit mappings take precedence over listed values. Shared values select every
  /// matching branch, while an implicit name belongs to its first claimant.
  pub fn branch_tags(&self, discriminator: &Discriminator, branches: &[UnionVariantSpec]) -> Option<Vec<BranchTags>> {
    let graph = self.context.graph();
    let property = &discriminator.property_name;
    let by_target = SchemaRegistry::mapping_targets(discriminator)
      .into_iter()
      .map(|(value, target)| (graph.alias_target(&target), value))
      .into_group_map();
    let has_mapping = !by_target.is_empty();
    let mut mapped = BTreeSet::new();
    let mut open = BTreeSet::new();
    let mut claims = Vec::with_capacity(branches.len());
    for branch in branches {
      let listed = self.listed_tags(branch, property);
      let values = branch
        .ref_name
        .as_ref()
        .and_then(|name| by_target.get(&graph.alias_target(name)))
        .cloned()
        .unwrap_or_default();
      mapped.extend(values.iter().cloned());
      if values.is_empty() || listed.dispatches {
        open.extend(listed.values.iter().cloned());
      }
      claims.push((branch, listed, values));
    }
    open.retain(|value| !mapped.contains(value));
    let mut taken = mapped;
    taken.extend(open.iter().cloned());

    let mut tags = Vec::with_capacity(branches.len());
    for (branch, listed, mut values) in claims {
      let has_list = !listed.values.is_empty();
      values.extend(listed.values.into_iter().filter(|value| open.contains(value)));
      let lacks_property = values.is_empty() && !listed.is_declared;
      if values.is_empty() {
        let names = self.own_names(branch, property, has_mapping && listed.admits_name);
        values.extend(names.into_iter().filter(|name| taken.insert(name.clone())));
      }
      tags.push(BranchTags {
        untagged: !listed.is_object || lacks_property || (values.is_empty() && !has_list),
        values,
        scalar: listed.scalar,
        constant: branch.resolved_schema.const_value.clone(),
      });
    }

    let selects_any = tags.iter().any(|tags| !tags.values.is_empty());
    let selects_every_reference =
      iter::zip(&tags, branches).all(|(tags, branch)| !tags.values.is_empty() || branch.ref_name.is_none());
    let tells_apart = tags.len() == 1 || !tags.iter().map(|tags| &tags.values).all_equal();
    (selects_any && (has_mapping || (selects_every_reference && tells_apart))).then_some(tags)
  }

  /// Returns the values that a referenced branch goes by when it has no other: the one its schema
  /// carries as the subtype of a base, then, if `admits_name`, its schema name.
  fn own_names(&self, branch: &UnionVariantSpec, property: &str, admits_name: bool) -> Vec<String> {
    let Some(name) = &branch.ref_name else {
      return vec![];
    };
    let graph = self.context.graph();
    let inherited = graph
      .parent(name)
      .and_then(|parent| graph.resolved(parent))
      .and_then(|schema| schema.discriminator.as_ref())
      .filter(|discriminator| discriminator.property_name == property)
      .map(SchemaRegistry::mapping_targets)
      .into_iter()
      .flatten()
      .filter_map(|(tag, target)| (target == *name).then_some(tag));
    let implicit = admits_name.then(|| name.clone());
    inherited.chain(implicit).collect()
  }

  /// Reads what a branch's own schema says about the discriminator `property`.
  fn listed_tags(&self, branch: &UnionVariantSpec, property: &str) -> ListedTags {
    let graph = self.context.graph();
    let own = &branch.resolved_schema;
    let is_base = branch
      .ref_name
      .as_ref()
      .is_some_and(|name| !graph.subtypes(name).is_empty());
    if own.has_union() || is_base {
      let values = own
        .discriminator
        .iter()
        .filter(|discriminator| discriminator.property_name == property)
        .flat_map(|discriminator| SchemaRegistry::mapping_targets(discriminator).into_keys())
        .collect();
      return ListedTags {
        values,
        dispatches: true,
        is_object: is_base,
        is_declared: is_base,
        ..Default::default()
      };
    }

    let merged = if own.has_intersection() {
      graph.merge_inline(own).map_or(Cow::Borrowed(own), Cow::Owned)
    } else {
      Cow::Borrowed(own)
    };
    let declared = merged
      .properties
      .get(property)
      .and_then(|declared| declared.resolve_object(graph.spec()).ok());
    let values = declared.as_ref().map(SchemaExt::declared_tags).unwrap_or_default();
    ListedTags {
      dispatches: false,
      is_object: merged.declares_object(),
      is_declared: declared.is_some(),
      scalar: declared.as_ref().is_some_and(|declared| {
        declared.is_numeric()
          || declared.is_single_type(SchemaType::Boolean)
          || declared
            .const_value
            .iter()
            .chain(&declared.enum_values)
            .any(|value| value.is_number() || value.is_boolean())
      }),
      admits_name: merged.declares_object()
        && values.is_empty()
        && declared.as_ref().is_none_or(SchemaExt::is_string_type),
      values,
    }
  }

  /// Match tags after sorting, then choose the first non-recursive default in dispatch order.
  pub fn tagged_variants(
    &self,
    discriminator: &Discriminator,
    variants: &[VariantDef],
    mut tags: BTreeMap<EnumVariantToken, BranchTags>,
    derivable: &BTreeSet<EnumVariantToken>,
  ) -> Vec<DiscriminatedVariant> {
    let mut tagged = variants
      .iter()
      .map(|variant| {
        let BranchTags {
          values,
          untagged,
          constant,
          ..
        } = tags.remove(&variant.name).expect("each branch has a tag decision");
        let payload = variant.single_wrapped_type();
        DiscriminatedVariant::builder()
          .variant_name(variant.name.clone())
          .type_name(payload.map_or_else(|| TypeRef::new(RustPrimitive::Unit), Clone::clone))
          .maybe_constant(constant.filter(|_| payload.is_none()))
          .discriminator_values(values)
          .untagged(untagged)
          .build()
      })
      .collect::<Vec<_>>();

    if !self.context.config().sort_enum_variants() && discriminator.mapping.is_some() {
      let positions = SchemaRegistry::mapping_targets(discriminator);
      tagged.sort_by_key(|variant| {
        variant
          .discriminator_values
          .first()
          .and_then(|value| positions.get_index_of(value))
          .unwrap_or(positions.len())
      });
    }
    if let Some(default) = tagged
      .iter_mut()
      .find(|variant| derivable.contains(&variant.variant_name))
    {
      default.default = true;
    }
    tagged
  }
}

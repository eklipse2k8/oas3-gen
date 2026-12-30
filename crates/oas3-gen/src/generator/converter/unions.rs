use std::{
  collections::{BTreeMap, BTreeSet},
  iter,
  rc::Rc,
};

use anyhow::Context;
use indexmap::IndexMap;
use itertools::Itertools;
use oas3::spec::{Discriminator, ObjectSchema, Schema};

use super::{
  ConversionOutput,
  methods::MethodGenerator,
  union_types::{CollisionStrategy, UnionVariantSpec, variants_to_cache_key},
  value_enums::{ValueEnumBuilder, scalar_repr, variant_matches_value},
  variants::VariantBuilder,
};
use crate::{
  generator::{
    ast::{
      Documentation, EnumDefault, EnumDefaultValue, EnumToken, EnumVariantToken, RustPrimitive, RustType, TypeRef,
      VariantContent, VariantDef,
    },
    converter::{ConverterContext, discriminator::DiscriminatorConverter},
    naming::{
      identifiers::ensure_unique,
      inference::{NormalizedVariant, strip_common_affixes},
    },
    schema_registry::SchemaRegistry,
  },
  utils::{SchemaExt, SchemaInspect, SchemaRefName, SchemaResolveExt},
};

#[derive(Clone, Debug)]
pub struct EnumConverter {
  context: Rc<ConverterContext>,
  value_enum_builder: ValueEnumBuilder,
}

impl EnumConverter {
  /// Creates a new enum converter with the specified converter context.
  ///
  /// The converter inherits case-sensitivity, variant ordering, and collision
  /// settings from the context's [`CodegenConfig`] and uses them to configure
  /// the underlying [`ValueEnumBuilder`].
  pub fn new(context: Rc<ConverterContext>) -> Self {
    let config = context.config();
    let strategy = if config.preserve_case_variants() {
      CollisionStrategy::Preserve
    } else {
      CollisionStrategy::Deduplicate
    };
    let value_enum_builder =
      ValueEnumBuilder::new(config.case_insensitive_enums(), config.sort_enum_variants(), strategy);
    Self {
      context,
      value_enum_builder,
    }
  }

  /// Converts an OpenAPI string enum schema into a Rust enum type.
  ///
  /// Extracts the `enum` values from the schema and generates a Rust enum
  /// with PascalCase variant names and `#[serde(rename)]` attributes preserving
  /// the original JSON string values.
  pub fn convert_value_enum(&self, name: &str, schema: &ObjectSchema) -> RustType {
    let variants = schema.extract_enum_entries(self.context.graph().spec());
    let name = self.context.graph().definition_name(name);
    self
      .value_enum_builder
      .build_enum_from_variants(name, schema, variants, false)
  }

  /// Converts an `anyOf` of listed string values and a freeform `{ "type": "string" }`
  /// into a `#[non_exhaustive]` value enum that holds unlisted values in a trailing
  /// `Other(String)` variant.
  ///
  /// Returns `None` when the schema isn't that pattern: a `oneOf`, a union without
  /// a freeform string branch, or one whose listed values are absent or not all
  /// strings.
  pub fn try_convert_non_exhaustive_enum(&self, name: &str, schema: &ObjectSchema) -> Option<RustType> {
    let spec = self.context.graph().spec();
    if !schema.one_of.is_empty() || !schema.has_unconstrained_string_variant(spec) {
      return None;
    }

    let variants = schema.extract_enum_entries(spec);
    (!variants.is_empty() && scalar_repr(schema, &variants).is_none()).then(|| {
      self
        .value_enum_builder
        .build_enum_from_variants(name, schema, variants, true)
    })
  }

  /// Converts a `oneOf` or `anyOf` whose every non-null branch is a `const` into a
  /// closed value enum, the same type an `enum` array of those values produces.
  ///
  /// Returns `None` when any branch carries a payload or no branch has a `const`.
  pub fn try_convert_const_union(&self, name: &str, schema: &ObjectSchema) -> Option<RustType> {
    let spec = self.context.graph().spec();
    if !schema.is_const_union(spec) {
      return None;
    }

    let variants = schema.extract_enum_entries(spec);
    (!variants.is_empty()).then(|| {
      self
        .value_enum_builder
        .build_enum_from_variants(name, schema, variants, false)
    })
  }
}

#[derive(Clone, Debug)]
pub struct UnionConverter {
  context: Rc<ConverterContext>,
  variant_builder: VariantBuilder,
  enum_converter: EnumConverter,
  method_generator: MethodGenerator,
  discriminator_converter: DiscriminatorConverter,
}

impl UnionConverter {
  /// Creates a new union converter with the specified converter context.
  ///
  /// Initializes internal builders for variant construction, non-exhaustive
  /// enum generation (anyOf with freeform strings), and helper method generation.
  pub fn new(context: Rc<ConverterContext>) -> Self {
    let variant_builder = VariantBuilder::new(context.clone());
    let enum_converter = EnumConverter::new(context.clone());
    let method_generator = MethodGenerator::new(context.clone());
    let discriminator_converter = DiscriminatorConverter::new(context.clone());

    Self {
      context,
      variant_builder,
      enum_converter,
      method_generator,
      discriminator_converter,
    }
  }

  /// Converts an OpenAPI `oneOf` or `anyOf` schema into a Rust enum type.
  ///
  /// For `anyOf` schemas containing both enumerated values and a freeform string
  /// branch, produces a non-exhaustive value enum ending in `Other(String)`.
  /// Otherwise, generates an untagged enum with one variant per union branch.
  ///
  /// If the schema has a discriminator mapping, upgrades the result to a
  /// discriminated enum with `#[serde(tag)]` instead of `#[serde(untagged)]`.
  ///
  /// Returns the main enum type plus any inline types generated for anonymous
  /// variant schemas.
  pub fn convert_union(&self, name: &str, schema: &ObjectSchema) -> anyhow::Result<ConversionOutput<RustType>> {
    let definition = self.context.graph().definition_name(name);
    if let Some(value_enum) = self
      .enum_converter
      .try_convert_non_exhaustive_enum(definition, schema)
      .or_else(|| self.enum_converter.try_convert_const_union(definition, schema))
    {
      return Ok(ConversionOutput::new(value_enum));
    }

    let output = self.collect_union_variants(name, schema)?;

    if !schema.enum_values.is_empty() {
      let variants = schema.extract_enum_entries(self.context.graph().spec());
      if !variants.is_empty()
        && let RustType::Enum(e) = &output.result
      {
        let cache_key = variants_to_cache_key(&variants);
        self
          .context
          .cache
          .borrow_mut()
          .register_enum(cache_key, e.name.to_string());
      }
    }

    Ok(output)
  }

  /// Builds enum variants from the union branches and assembles the final enum.
  ///
  /// Resolves each `oneOf` or `anyOf` branch to a variant spec, constructs
  /// [`VariantDef`]s, strips common name prefixes/suffixes for conciseness,
  /// and generates optional helper constructors.
  ///
  /// Attempts to upgrade to a discriminated enum if the schema contains a
  /// `discriminator` mapping; otherwise produces an untagged enum, whose derived
  /// `Default` is pinned to the first variant in layout order that can't recurse back
  /// into the union, even while the enum has no `Default` to derive.
  fn collect_union_variants(
    &self,
    component: &str,
    schema: &ObjectSchema,
  ) -> anyhow::Result<ConversionOutput<RustType>> {
    let name = self.context.graph().definition_name(component);
    let variants_src = if schema.one_of.is_empty() {
      &schema.any_of
    } else {
      &schema.one_of
    };

    let (variant_specs, has_null_variant) = self.collect_union_variant_specs(variants_src)?;
    let discriminator = schema
      .discriminator
      .clone()
      .or_else(|| self.implied_discriminator(schema));
    let branch_tags = discriminator
      .as_ref()
      .and_then(|discriminator| self.discriminator_converter.branch_tags(discriminator, &variant_specs));

    let (mut variants, inline_types, derivable) = itertools::process_results(
      variant_specs.into_iter().map(|spec| {
        let output = self.variant_builder.build_variant(name, &spec)?;
        let derivable = self.can_derive_default(component, &spec, &output.result);
        anyhow::Ok((output.result, output.inline_types, derivable))
      }),
      |iter| iter.multiunzip::<(Vec<_>, Vec<_>, Vec<_>)>(),
    )?;
    let inline_types = inline_types.into_iter().flatten().collect::<Vec<_>>();

    variants = strip_common_affixes(variants);
    let derivable_names = variants
      .iter()
      .zip(derivable)
      .filter(|(_, derivable)| *derivable)
      .map(|(variant, _)| variant.name.clone())
      .collect::<BTreeSet<_>>();
    let tags_by_variant = branch_tags.map(|tags| {
      let names = variants.iter().map(|variant| variant.name.clone());
      names.zip(tags).collect::<BTreeMap<_, _>>()
    });

    if self.context.config().sort_enum_variants() {
      variants.sort_by_cached_key(|variant| (accepts_any_value(variant), variant.name.to_string()));
    }
    let pinned_default = variants
      .iter()
      .find(|variant| derivable_names.contains(&variant.name))
      .map(|variant| variant.name.clone());

    variants = plain_strings_last(variants);
    let default_mode = self.resolve_default_mode(schema, &mut variants, &inline_types, has_null_variant);
    variants = arrays_first(variants);

    let methods = if self.context.config().no_helpers() {
      vec![]
    } else {
      self.method_generator.build_constructors(&variants, &inline_types, name)
    };

    let docs = Documentation::from_optional(schema.description.as_ref());
    let mut main_enum = if let Some((discriminator, tags)) = discriminator.zip(tags_by_variant) {
      let scalar_tags = tags.values().any(|tags| tags.scalar);
      let tagged = self
        .discriminator_converter
        .tagged_variants(&discriminator, &variants, tags, &derivable_names);
      RustType::discriminated_enum()
        .name(&EnumToken::from_raw(name))
        .docs(docs)
        .discriminator_field(discriminator.property_name)
        .scalar_tags(scalar_tags)
        .variants(tagged)
        .methods(methods)
        .call()
    } else {
      RustType::untagged_enum()
        .name(name)
        .docs(docs)
        .variants(variants)
        .methods(methods)
        .default_mode(default_mode)
        .call()
    };

    if let RustType::Enum(enum_def) = &mut main_enum
      && let Some(pinned) = pinned_default
      && !enum_def.variants.iter().any(|variant| variant.default)
      && let Some(position) = enum_def.variants.iter().position(|variant| variant.name == pinned)
      && position > 0
    {
      enum_def.variants[position].default = true;
    }

    Ok(ConversionOutput::with_inline_types(main_enum, inline_types))
  }

  /// Whether a derived `Default` may construct `variant` without recursing back into the
  /// union `union_name`. An inline union has no node in the graph, so any cyclic
  /// dependency counts as a way back.
  fn can_derive_default(&self, union_name: &str, spec: &UnionVariantSpec, variant: &VariantDef) -> bool {
    if variant
      .single_wrapped_type()
      .is_none_or(|payload| payload.is_array || payload.nullable)
    {
      return true;
    }
    let registry = self.context.graph();
    let inline_union = !registry.contains(union_name);
    !registry
      .collect(&spec.resolved_schema, self.context.cache().union_fingerprints())
      .iter()
      .any(|dependency| registry.reaches(dependency, union_name) || (inline_union && registry.is_cyclic(dependency)))
  }

  /// Returns a discriminator for the first property whose constants tell the branches of a union
  /// apart, or `None` if no property does.
  ///
  /// When every non-null branch is a `$ref` to an object schema that requires the
  /// same property and fixes it to a distinct string `const`, that property
  /// identifies the branch. Left untagged, the first branch whose fields fit would
  /// win instead, because a constant property is never checked on input.
  /// Branches that accept any value don't count either.
  fn implied_discriminator(&self, schema: &ObjectSchema) -> Option<Discriminator> {
    let spec = self.context.graph().spec();
    let mut branches = vec![];
    for branch in schema.union_variants() {
      if matches!(branch, Schema::Boolean(_)) || branch.as_inline().is_some_and(is_null_or_unconstrained) {
        continue;
      }
      let ref_path = branch.ref_path()?;
      let resolved = branch.resolve_object(spec).ok()?;
      if !resolved.is_null() {
        branches.push((ref_path.to_owned(), resolved));
      }
    }
    if branches.len() < 2 {
      return None;
    }

    let mut tags_by_property = IndexMap::<&str, Vec<String>>::new();
    for (_, branch) in &branches {
      for property in &branch.required {
        if let Some(tag) = SchemaRegistry::extract_const_discriminator_value(branch, property) {
          tags_by_property.entry(property).or_default().push(tag);
        }
      }
    }

    let (property, tags) = tags_by_property
      .into_iter()
      .find(|(_, tags)| tags.len() == branches.len() && tags.iter().all_unique())?;
    let ref_paths = branches.iter().map(|(ref_path, _)| ref_path.clone());
    Some(Discriminator {
      property_name: property.to_owned(),
      mapping: Some(iter::zip(tags, ref_paths).collect()),
    })
  }

  fn resolve_default_mode(
    &self,
    schema: &ObjectSchema,
    variants: &mut [VariantDef],
    inline_types: &[RustType],
    has_null_variant: bool,
  ) -> EnumDefault {
    let default = schema.default.as_ref().filter(|v| !v.is_null());
    if let Some(value) = default
      && let Ok(normalized) = NormalizedVariant::try_from(value)
      && let Some(unit) = variants
        .iter_mut()
        .find(|v| v.content == VariantContent::Unit && variant_matches_value(v, &normalized.rename_value))
    {
      unit.default = true;
      return EnumDefault::Derive;
    }
    if let Some(value) = default
      && let Some(payload) = self.match_default_payload(value, variants, inline_types)
    {
      return EnumDefault::Value(payload);
    }

    if has_null_variant {
      EnumDefault::None
    } else {
      EnumDefault::Derive
    }
  }

  fn match_default_payload(
    &self,
    value: &serde_json::Value,
    variants: &mut [VariantDef],
    inline_types: &[RustType],
  ) -> Option<EnumDefaultValue> {
    let normalized = NormalizedVariant::try_from(value).ok()?;

    variants.iter_mut().find_map(|variant| {
      let type_ref = variant.single_wrapped_type().filter(|t| !t.is_array)?;
      let enum_variants = self.method_generator.resolve_enum_value_defs(type_ref, inline_types);
      let payload = wrapped_default_payload(type_ref, value, &normalized.rename_value, &enum_variants)?;
      variant.default = true;
      Some(payload)
    })
  }

  /// Extracts variant specifications from raw union branch references.
  ///
  /// For each branch, resolves the schema reference, infers a variant name
  /// (from `$ref` path, schema `title`, or positional fallback), and ensures
  /// uniqueness across all variants. Null schemas are skipped as they represent
  /// nullable wrappers rather than distinct variants; the returned flag records
  /// whether any null branch was seen.
  fn collect_union_variant_specs(&self, variants_src: &[Schema]) -> anyhow::Result<(Vec<UnionVariantSpec>, bool)> {
    let mut specs = vec![];
    let mut seen_names = BTreeSet::new();
    let mut has_null_variant = false;

    for (i, variant_ref) in variants_src.iter().enumerate() {
      let resolved = variant_ref
        .resolve_object(self.context.graph().spec())
        .context(format!("Schema resolution failed for union variant {i}"))?;

      if resolved.is_null() {
        has_null_variant = true;
        continue;
      }

      let ref_name = variant_ref.schema_ref_name().or_else(|| {
        if resolved.all_of.len() == 1 {
          resolved.all_of[0].schema_ref_name()
        } else {
          None
        }
      });

      let label = ref_name
        .as_deref()
        .map(|name| self.context.graph().definition_name(name));
      let base_name = resolved.infer_union_variant_label(label, i);
      let variant_name = ensure_unique(&base_name, &seen_names);
      seen_names.insert(variant_name.clone());

      specs.push(UnionVariantSpec {
        variant_name: EnumVariantToken::new(variant_name),
        resolved_schema: resolved,
        ref_name,
      });
    }

    Ok((specs, has_null_variant))
  }
}

/// Whether an inline union branch is `null` or accepts any value.
fn is_null_or_unconstrained(branch: &ObjectSchema) -> bool {
  branch.is_null() || branch.without_annotations() == ObjectSchema::default()
}

/// Moves variants wrapping a plain `String` after the others, keeping their relative order.
///
/// An untagged enum deserializes into the first variant that accepts the input, and a
/// `String` accepts every JSON string, so trying it first would shadow wrapped value enums
/// such as `Chat(Chat)`.
/// Only the variants at the end that accept any value stay behind it.
fn plain_strings_last(variants: Vec<VariantDef>) -> Vec<VariantDef> {
  let last_specific = variants
    .iter()
    .rposition(|variant| !is_plain_string(variant) && !accepts_any_value(variant));
  variants
    .into_iter()
    .enumerate()
    .sorted_by_key(|(position, variant)| {
      let is_string = is_plain_string(variant);
      let is_catch_all = !is_string && last_specific.is_none_or(|last| *position > last);
      (is_catch_all, is_string)
    })
    .map(|(_, variant)| variant)
    .collect()
}

/// Whether the variant wraps a plain `String`.
fn is_plain_string(variant: &VariantDef) -> bool {
  variant.single_wrapped_type().is_some_and(TypeRef::is_string_like)
}

/// Whether the variant wraps a `serde_json::Value`, which every JSON value decodes into.
fn accepts_any_value(variant: &VariantDef) -> bool {
  variant
    .single_wrapped_type()
    .is_some_and(|t| t.base_type == RustPrimitive::Value && !t.is_array)
}

/// Moves variants wrapping an array ahead of the others, keeping their relative order.
///
/// A struct with `#[serde(default)]` deserializes from an empty JSON array, so trying it
/// first would shadow `Array(Vec<T>)`. An array variant only accepts a JSON array, which no
/// object variant validly matches.
fn arrays_first(variants: Vec<VariantDef>) -> Vec<VariantDef> {
  let wraps_array = |variant: &VariantDef| variant.single_wrapped_type().is_some_and(|t| t.is_array);
  variants
    .into_iter()
    .sorted_by_key(|variant| !wraps_array(variant))
    .collect()
}

/// Builds the payload for a union variant wrapping the non-array `type_ref` from a schema
/// `default`.
///
/// `enum_variants` are the variants of the enum `type_ref` names, or empty when it names
/// anything else; only unit variants are considered. When there are any, the default is
/// accepted only through the one whose wire value is `rename_value`. Otherwise it is
/// accepted when its JSON kind fits the primitive. Returns `None` when the variant cannot
/// hold the value.
pub fn wrapped_default_payload(
  type_ref: &TypeRef,
  value: &serde_json::Value,
  rename_value: &str,
  enum_variants: &[VariantDef],
) -> Option<EnumDefaultValue> {
  let mut unit_variants = enum_variants
    .iter()
    .filter(|v| matches!(v.content, VariantContent::Unit))
    .peekable();
  if unit_variants.peek().is_some() {
    return unit_variants
      .find(|v| variant_matches_value(v, rename_value))
      .map(|inner| EnumDefaultValue {
        value: value.clone(),
        inner_variant: Some(inner.name.clone()),
      });
  }

  let accepts = match (&type_ref.base_type, value) {
    (RustPrimitive::String, serde_json::Value::String(_)) | (RustPrimitive::Bool, serde_json::Value::Bool(_)) => true,
    (primitive, serde_json::Value::Number(_)) if primitive.is_float() => true,
    (primitive, serde_json::Value::Number(n)) if primitive.is_integer() => n.is_i64() || n.is_u64(),
    _ => false,
  };

  accepts.then(|| EnumDefaultValue {
    value: value.clone(),
    inner_variant: None,
  })
}

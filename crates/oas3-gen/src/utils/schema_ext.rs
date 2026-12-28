use http::header::CONTENT_TYPE;
use inflections::Inflect;
use itertools::Itertools;
use oas3::{
  Map, Spec,
  spec::{FromRef, Header, ObjectOrReference, ObjectSchema, RefError, Schema, SchemaType, SchemaTypeSet},
};
use serde_json::Value;

use crate::{
  generator::{
    ast::{Documentation, VariantContent, VariantDef},
    naming::{
      constants::{REQUEST_BODY_SUFFIX, RESPONSE_PREFIX, RESPONSE_SUFFIX},
      identifiers::{sanitize, to_rust_type_name},
      inference::{NormalizedVariant, extract_common_variant_prefix},
    },
  },
  utils::refs::{SchemaInspect, SchemaRefName},
};

pub trait SchemaResolveExt {
  fn resolve_object(&self, spec: &Spec) -> Result<ObjectSchema, RefError>;
}

impl SchemaResolveExt for ObjectOrReference<ObjectSchema> {
  fn resolve_object(&self, spec: &Spec) -> Result<ObjectSchema, RefError> {
    match self {
      ObjectOrReference::Object(schema) => Ok(schema.clone()),
      ObjectOrReference::Ref { ref_path, .. } => match Schema::from_ref(spec, ref_path)? {
        Schema::Object(resolved) => match *resolved {
          ObjectOrReference::Object(schema) => Ok(schema),
          ObjectOrReference::Ref { ref_path, .. } => Err(RefError::Unresolvable(ref_path)),
        },
        Schema::Boolean(_) => Ok(ObjectSchema::default()),
      },
    }
  }
}

impl SchemaResolveExt for Schema {
  fn resolve_object(&self, spec: &Spec) -> Result<ObjectSchema, RefError> {
    match self {
      Schema::Object(obj_ref) => obj_ref.resolve_object(spec),
      Schema::Boolean(_) => Ok(ObjectSchema::default()),
    }
  }
}

pub trait Resolvable {
  type Output;
  fn try_resolve(self, spec: &Spec) -> Option<Self::Output>;
}

impl<T: FromRef> Resolvable for &ObjectOrReference<T> {
  type Output = T;
  fn try_resolve(self, spec: &Spec) -> Option<T> {
    self.resolve(spec).ok()
  }
}

impl Resolvable for &Schema {
  type Output = ObjectSchema;
  fn try_resolve(self, spec: &Spec) -> Option<ObjectSchema> {
    self.resolve_object(spec).ok()
  }
}

/// Resolve a Map or filter out items
impl<'a, K, T: FromRef> Resolvable for (&'a K, &'a ObjectOrReference<T>) {
  type Output = (&'a K, T);
  fn try_resolve(self, spec: &Spec) -> Option<(&'a K, T)> {
    let value = self.1.resolve(spec).ok()?;
    Some((self.0, value))
  }
}

impl<'a, K> Resolvable for (&'a K, &'a Schema) {
  type Output = (&'a K, ObjectSchema);
  fn try_resolve(self, spec: &Spec) -> Option<(&'a K, ObjectSchema)> {
    let value = self.1.resolve_object(spec).ok()?;
    Some((self.0, value))
  }
}

pub trait SchemaExtIters: Iterator {
  fn resolve_all(self, spec: &Spec) -> impl Iterator<Item = <Self::Item as Resolvable>::Output>
  where
    Self::Item: Resolvable;
}

impl<I: Iterator> SchemaExtIters for I {
  fn resolve_all(self, spec: &Spec) -> impl Iterator<Item = <Self::Item as Resolvable>::Output>
  where
    Self::Item: Resolvable,
  {
    self.filter_map(|item| item.try_resolve(spec))
  }
}

/// Extension methods for reading the headers that a `Response` or an `Encoding` declares.
pub trait HeadersExt {
  /// Returns the resolved headers in declaration order, without `Content-Type`, which the
  /// OpenAPI specification says to ignore.
  fn declared(&self, spec: &Spec) -> impl Iterator<Item = (&String, Header)>;
}

impl HeadersExt for Map<String, ObjectOrReference<Header>> {
  fn declared(&self, spec: &Spec) -> impl Iterator<Item = (&String, Header)> {
    self
      .iter()
      .resolve_all(spec)
      .filter(|(name, _)| !name.eq_ignore_ascii_case(CONTENT_TYPE.as_str()))
  }
}

/// Extension methods for `ObjectSchema` to query its type properties conveniently.
pub trait SchemaExt {
  /// Returns true if the schema represents a primitive type (no properties, oneOf, anyOf, allOf).
  fn is_primitive(&self) -> bool;

  /// Returns true if the schema is explicitly null type.
  fn is_null(&self) -> bool;

  /// Returns true if the schema is a nullable placeholder (pure null or empty object with null).
  /// This includes schemas like `{type: "null"}` and `{type: ["object", "null"]}` with no properties.
  fn is_nullable_object(&self) -> bool;

  /// Returns true if the schema is an array type.
  fn is_array(&self) -> bool;

  /// Returns true if the schema is a string type.
  fn is_string(&self) -> bool;

  /// Returns true if the schema is an object type.
  fn is_object(&self) -> bool;

  /// Returns true if the schema is a numeric type (integer or number).
  fn is_numeric(&self) -> bool;

  /// Returns true if the schema is a nullable array type `[array, null]`.
  fn is_nullable_array(&self) -> bool;

  /// Returns true if the schema has exactly the single specified type.
  fn is_single_type(&self, schema_type: SchemaType) -> bool;

  /// Returns the single `SchemaType` if exactly one is defined, None otherwise.
  fn single_type(&self) -> Option<SchemaType>;

  /// Returns the non-null type from a two-type nullable set (e.g., `[string, null]` -> `string`).
  fn non_null_type(&self) -> Option<SchemaType>;

  /// Returns true if the schema represents an inline object definition.
  /// This excludes enums, unions, arrays, and schemas without properties.
  fn is_inline_object(&self) -> bool;

  /// Returns true if the schema is a discriminated base type with a non-empty mapping.
  fn is_discriminated_base_type(&self) -> bool;

  /// Returns true if the schema has no type constraints (no properties, no type info).
  /// An empty schema `{}` or one with only `additionalProperties: {}` both return true,
  /// as neither constrains the shape of the data.
  fn is_empty_object(&self) -> bool;

  /// Returns true if the schema has inline oneOf or anyOf variants.
  fn has_union(&self) -> bool;

  /// Returns true if this is an array with inline union items (oneOf/anyOf in items).
  fn has_inline_union_array_items(&self, spec: &Spec) -> bool;

  /// Extracts the inline array items schema if present and not a reference.
  /// Returns None if: no items, items is a boolean schema, or items is a $ref.
  fn inline_array_items<'a>(&'a self, spec: &'a Spec) -> Option<ObjectSchema>;

  /// Returns true if the schema has enum values defined.
  fn has_enum_values(&self) -> bool;

  /// Returns true if the schema has multiple enum values that a user can choose between.
  ///
  /// A single-value enum is semantically equivalent to `const` (no choice exists),
  /// so this returns `false` for `enum: ["only_value"]` and `true` for `enum: ["a", "b"]`.
  fn has_selectable_values(&self) -> bool;

  /// Returns true if the schema has an inline enum (multiple enum values directly or in array items).
  fn has_inline_enum(&self, spec: &Spec) -> bool;

  /// Whether the union generates a closed value enum from its non-null branches.
  fn is_const_union(&self, spec: &Spec) -> bool;

  /// Returns true if the schema has allOf composition.
  fn has_intersection(&self) -> bool;

  /// Returns the reference a schema only annotates, as in
  /// `{ "allOf": [{ "$ref": "..." }], "default": "a" }`: a single `allOf` reference
  /// alongside annotations such as `default` or `description`, but no keywords that
  /// change the type.
  fn annotated_ref(&self) -> Option<&Schema>;

  /// Returns true if the schema requires a dedicated type definition.
  /// This includes schemas with enum values, oneOf/anyOf unions, or typed object properties.
  fn requires_type_definition(&self) -> bool;

  /// Returns an iterator over all union variants (`anyOf` and `oneOf`) in a schema.
  ///
  /// # Example
  /// ```text
  /// schema.any_of = [A, B], schema.one_of = [C] => yields A, B, C
  /// ```
  fn union_variants(&self) -> impl Iterator<Item = &Schema>;

  /// Returns the union variants slice and kind, or None if not a union.
  ///
  /// This is the preferred method when you need both the variants and the union kind
  /// (oneOf vs anyOf) together, avoiding duplicate logic.
  fn union_variants_with_kind(&self) -> Option<&[Schema]>;

  /// Returns the text of each string, number, and boolean that the schema's `const` or `enum`
  /// lists.
  fn declared_tags(&self) -> Vec<String>;

  /// Returns true if the schema itself declares an object.
  fn declares_object(&self) -> bool;

  /// Returns the schema without the keywords that only describe it.
  fn without_annotations(&self) -> ObjectSchema;

  /// Returns true if any variant in the union is a null type.
  fn has_null_variant(&self, spec: &Spec) -> bool;

  /// Returns the first non-null variant in a union, if present.
  fn find_non_null_variant<'a>(&'a self, spec: &Spec) -> Option<&'a Schema>;

  /// Returns the single non-null variant if this union has exactly one.
  /// Returns None if there are 0 or 2+ non-null variants.
  fn single_non_null_variant<'a>(&'a self, spec: &Spec) -> Option<&'a Schema>;

  /// Returns the single `SchemaType` if exactly one is defined, or the non-null type
  /// from a two-type nullable set (e.g., `[string, null]` -> `string`).
  fn single_type_or_nullable(&self) -> Option<SchemaType>;

  /// Returns true if the schema is a string type (including nullable string).
  fn is_string_type(&self) -> bool;

  /// Returns true if schema is an unconstrained string type (no enum/const restrictions).
  ///
  /// # Example
  /// ```text
  /// { "type": "string" }                    => true
  /// { "type": "string", "enum": ["a"] }     => false
  /// { "type": "string", "const": "x" }      => false
  /// ```
  fn is_unconstrained_string(&self) -> bool;

  /// Returns true if schema has enum values or a const constraint.
  ///
  /// # Example
  /// ```text
  /// { "enum": ["a", "b"] }  => true
  /// { "const": "x" }        => true
  /// { "type": "string" }    => false
  /// ```
  fn is_constrained(&self) -> bool;

  /// Returns true if any `anyOf`/`oneOf` variant, after resolving `$ref`s, is an
  /// unconstrained string, so the union accepts strings beyond any values it lists.
  fn has_unconstrained_string_variant(&self, spec: &Spec) -> bool;

  /// Infers a variant name for an inline schema in a union.
  fn infer_variant_name(&self, index: usize) -> String;

  /// Infers a union variant label from the schema, checking const value, ref name, and title.
  fn infer_union_variant_label(&self, ref_name: Option<&str>, index: usize) -> String;

  /// Infers a variant name for an object schema based on its properties.
  fn infer_object_variant_name(&self) -> String;

  /// Infers a name from the schema's required fields if exactly one exists.
  fn infer_name_from_required_fields(&self) -> Option<String>;

  /// Infers a name from the schema's $ref properties if exactly one exists.
  fn infer_name_from_ref_properties(&self) -> Option<String>;

  /// Infers a name from the schema's properties if exactly one exists.
  fn infer_name_from_single_property(&self) -> Option<String>;

  /// Infers a name for an inline schema based on its context (path, operation).
  ///
  /// Checks in order: title, single property name, path segments.
  fn infer_name_from_context(&self, path: &str, context: &str) -> String;

  /// Returns `Iterator` of `VariantDef` for constrained values from enums or consts.
  fn constrained_values_to_variants(&self) -> impl Iterator<Item = VariantDef>;

  /// Extracts all enum variant definitions from the schema.
  ///
  /// Handles multiple patterns:
  /// - Direct `enum` arrays: each value becomes a unit variant
  /// - `const` values: single variant with schema's docs/deprecated
  /// - oneOf/anyOf with const variants: per-variant metadata preserved
  /// - Non-exhaustive enum patterns: known values extracted from constrained variants
  ///
  /// Returns fully-constructed `VariantDef`s with normalized names, serde attributes,
  /// documentation, and deprecated status from the source schema when available.
  fn extract_enum_entries(&self, spec: &Spec) -> Vec<VariantDef>;

  /// Returns the enum variant descriptions from the first supported vendor
  /// extension (`x-enum-descriptions`, `x-speakeasy-enum-descriptions`, or
  /// `x-google-enum-descriptions`), or an empty vec when none is present.
  fn extract_enum_descriptions(&self) -> Vec<String>;
}

impl SchemaExt for ObjectSchema {
  fn is_primitive(&self) -> bool {
    self.properties.is_empty()
      && self.one_of.is_empty()
      && self.any_of.is_empty()
      && self.all_of.is_empty()
      && self.enum_values.len() <= 1
      && (self.schema_type.is_some() || self.enum_values.is_empty())
  }

  fn is_null(&self) -> bool {
    self.is_single_type(SchemaType::Null)
  }

  fn is_nullable_object(&self) -> bool {
    if self.is_null() {
      return true;
    }
    if let Some(SchemaTypeSet::Multiple(types)) = &self.schema_type {
      types.contains(&SchemaType::Null)
        && types.contains(&SchemaType::Object)
        && self.properties.is_empty()
        && self.additional_properties.is_none()
    } else {
      false
    }
  }

  fn is_array(&self) -> bool {
    self.is_single_type(SchemaType::Array)
  }

  fn is_string(&self) -> bool {
    self.is_single_type(SchemaType::String)
  }

  fn is_object(&self) -> bool {
    self.is_single_type(SchemaType::Object)
  }

  fn is_numeric(&self) -> bool {
    matches!(
      &self.schema_type,
      Some(SchemaTypeSet::Single(SchemaType::Number | SchemaType::Integer))
    )
  }

  fn is_nullable_array(&self) -> bool {
    match &self.schema_type {
      Some(SchemaTypeSet::Multiple(types)) => {
        types.len() == 2 && types.contains(&SchemaType::Array) && types.contains(&SchemaType::Null)
      }
      _ => false,
    }
  }

  fn is_single_type(&self, schema_type: SchemaType) -> bool {
    matches!(
      &self.schema_type,
      Some(SchemaTypeSet::Single(t)) if *t == schema_type
    )
  }

  fn single_type(&self) -> Option<SchemaType> {
    match &self.schema_type {
      Some(SchemaTypeSet::Single(t)) => Some(*t),
      _ => None,
    }
  }

  fn non_null_type(&self) -> Option<SchemaType> {
    match &self.schema_type {
      Some(SchemaTypeSet::Multiple(types)) if types.len() == 2 && types.contains(&SchemaType::Null) => {
        types.iter().find(|t| **t != SchemaType::Null).copied()
      }
      _ => None,
    }
  }

  fn is_inline_object(&self) -> bool {
    if !self.enum_values.is_empty() {
      return false;
    }

    if !self.one_of.is_empty() || !self.any_of.is_empty() {
      return false;
    }

    if self.is_array() {
      return false;
    }

    let is_object_type = self.single_type() == Some(SchemaType::Object) || self.schema_type.is_none();
    is_object_type && !self.properties.is_empty()
  }

  fn is_discriminated_base_type(&self) -> bool {
    self
      .discriminator
      .as_ref()
      .and_then(|d| d.mapping.as_ref().map(|m| !m.is_empty()))
      .unwrap_or(false)
      && !self.properties.is_empty()
  }

  fn is_empty_object(&self) -> bool {
    self.properties.is_empty()
      && self.one_of.is_empty()
      && self.any_of.is_empty()
      && self.all_of.is_empty()
      && self.enum_values.is_empty()
      && self.schema_type.is_none()
  }

  fn has_union(&self) -> bool {
    !self.one_of.is_empty() || !self.any_of.is_empty()
  }

  fn has_inline_union_array_items(&self, spec: &Spec) -> bool {
    if !self.is_array() {
      return false;
    }
    self.inline_array_items(spec).is_some_and(|items| items.has_union())
  }

  fn inline_array_items<'a>(&'a self, spec: &'a Spec) -> Option<ObjectSchema> {
    let items = self.items.as_deref()?;
    if items.ref_path().is_some() {
      return None;
    }
    items.resolve_object(spec).ok()
  }

  fn has_enum_values(&self) -> bool {
    !self.enum_values.is_empty()
  }

  fn has_selectable_values(&self) -> bool {
    self.enum_values.len() > 1
  }

  fn has_inline_enum(&self, spec: &Spec) -> bool {
    self.enum_values.len() > 1
      || self
        .inline_array_items(spec)
        .is_some_and(|items| items.enum_values.len() > 1)
  }

  fn is_const_union(&self, spec: &Spec) -> bool {
    let mut branches = self
      .union_variants()
      .resolve_all(spec)
      .filter(|branch| !branch.is_null())
      .peekable();
    branches.peek().is_some() && branches.all(|branch| branch.const_value.is_some())
  }

  fn has_intersection(&self) -> bool {
    !self.all_of.is_empty()
  }

  fn annotated_ref(&self) -> Option<&Schema> {
    let [reference] = self.all_of.as_slice() else {
      return None;
    };
    let only_annotates = reference.schema_ref_name().is_some()
      && self.schema_type.is_none()
      && self.properties.is_empty()
      && self.additional_properties.is_none()
      && self.items.is_none()
      && self.prefix_items.is_empty()
      && self.any_of.is_empty()
      && self.one_of.is_empty()
      && self.enum_values.is_empty()
      && self.const_value.is_none()
      && self.discriminator.is_none();
    only_annotates.then_some(reference)
  }

  fn requires_type_definition(&self) -> bool {
    self.has_enum_values() || self.has_union() || (!self.properties.is_empty() && self.additional_properties.is_none())
  }

  fn union_variants(&self) -> impl Iterator<Item = &Schema> {
    self.any_of.iter().chain(&self.one_of)
  }

  fn declared_tags(&self) -> Vec<String> {
    self
      .const_value
      .iter()
      .chain(&self.enum_values)
      .filter_map(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
        _ => None,
      })
      .unique()
      .collect()
  }

  fn declares_object(&self) -> bool {
    self.is_object() || !self.properties.is_empty() || self.additional_properties.is_some()
  }

  fn without_annotations(&self) -> ObjectSchema {
    ObjectSchema {
      title: None,
      description: None,
      examples: vec![],
      example: None,
      ..self.clone()
    }
  }

  fn union_variants_with_kind(&self) -> Option<&[Schema]> {
    match (!self.one_of.is_empty(), !self.any_of.is_empty()) {
      (true, false) => Some(&self.one_of),
      (false, true) => Some(&self.any_of),
      _ => None,
    }
  }

  fn has_null_variant(&self, spec: &Spec) -> bool {
    self.union_variants().any(|v| variant_is_nullable(v, spec))
  }

  fn find_non_null_variant<'a>(&'a self, spec: &Spec) -> Option<&'a Schema> {
    self.union_variants().find(|v| !variant_is_nullable(v, spec))
  }

  fn single_non_null_variant<'a>(&'a self, spec: &Spec) -> Option<&'a Schema> {
    let mut non_null_variants = self.union_variants().filter(|v| !variant_is_nullable(v, spec));
    let first = non_null_variants.next()?;
    non_null_variants.next().is_none().then_some(first)
  }

  fn single_type_or_nullable(&self) -> Option<SchemaType> {
    self.single_type().or_else(|| self.non_null_type())
  }

  fn is_string_type(&self) -> bool {
    matches!(self.single_type_or_nullable(), Some(SchemaType::String))
  }

  fn is_unconstrained_string(&self) -> bool {
    self.is_string_type() && !self.is_constrained()
  }

  fn is_constrained(&self) -> bool {
    !self.enum_values.is_empty() || self.const_value.is_some()
  }

  fn has_unconstrained_string_variant(&self, spec: &Spec) -> bool {
    self
      .union_variants()
      .resolve_all(spec)
      .any(|variant| variant.is_unconstrained_string())
  }

  fn infer_variant_name(&self, index: usize) -> String {
    if !self.enum_values.is_empty() {
      return "Enum".to_string();
    }
    if let Some(typ) = self.single_type_or_nullable() {
      return match typ {
        SchemaType::String => "String".to_string(),
        SchemaType::Number => "Number".to_string(),
        SchemaType::Integer => "Integer".to_string(),
        SchemaType::Boolean => "Boolean".to_string(),
        SchemaType::Array => "Array".to_string(),
        SchemaType::Object => self.infer_object_variant_name(),
        SchemaType::Null => "Null".to_string(),
      };
    }
    if self.schema_type.is_some() {
      return "Mixed".to_string();
    }
    let variants = if self.one_of.is_empty() {
      &self.any_of
    } else {
      &self.one_of
    };

    extract_common_variant_prefix(variants).map_or_else(|| format!("Variant{index}"), |c| c.name)
  }

  fn infer_union_variant_label(&self, ref_name: Option<&str>, index: usize) -> String {
    if let Some(const_value) = &self.const_value
      && let Ok(normalized) = NormalizedVariant::try_from(const_value)
    {
      return normalized.name;
    }

    if let Some(schema_name) = ref_name {
      return to_rust_type_name(schema_name);
    }

    if let Some(title) = &self.title {
      return to_rust_type_name(title);
    }

    self.infer_variant_name(index)
  }

  fn infer_object_variant_name(&self) -> String {
    if self.properties.is_empty() {
      return "Object".to_string();
    }

    if let Some(name) = self.infer_name_from_required_fields() {
      return name;
    }

    if let Some(name) = self.infer_name_from_ref_properties() {
      return name;
    }

    if let Some(name) = self.infer_name_from_single_property() {
      return name;
    }

    "Object".to_string()
  }

  fn infer_name_from_required_fields(&self) -> Option<String> {
    if self.required.len() == 1 {
      return Some(self.required[0].to_pascal_case());
    }
    None
  }

  fn infer_name_from_ref_properties(&self) -> Option<String> {
    let mut ref_names = self.properties.values().filter_map(SchemaRefName::schema_ref_name);

    if let Some(first) = ref_names.next()
      && ref_names.next().is_none()
    {
      return Some(first.to_pascal_case());
    }

    None
  }

  fn infer_name_from_single_property(&self) -> Option<String> {
    if self.properties.len() == 1 {
      return self.properties.keys().next().map(|name| name.to_pascal_case());
    }
    None
  }

  fn infer_name_from_context(&self, path: &str, context: &str) -> String {
    let is_request = context == REQUEST_BODY_SUFFIX;

    let with_suffix = |base: &str| {
      let sanitized_base = sanitize(base);
      if is_request {
        format!("{sanitized_base}{REQUEST_BODY_SUFFIX}")
      } else {
        format!("{sanitized_base}{RESPONSE_SUFFIX}")
      }
    };

    let with_context_suffix = |base: &str| {
      let sanitized_base = sanitize(base);
      if is_request {
        format!("{sanitized_base}{REQUEST_BODY_SUFFIX}")
      } else {
        format!("{sanitized_base}{context}{RESPONSE_SUFFIX}")
      }
    };

    if let Some(title) = &self.title {
      return with_suffix(title);
    }

    if self.properties.len() == 1
      && let Some((prop_name, _)) = self.properties.iter().next()
    {
      let singular = cruet::to_singular(prop_name);
      return with_suffix(&singular);
    }

    let segments = path
      .split('/')
      .filter(|s| !s.is_empty() && !s.starts_with('{'))
      .collect::<Vec<_>>();

    segments
      .last()
      .map(|&s| with_context_suffix(&cruet::to_singular(s)))
      .or_else(|| segments.first().map(|&s| with_context_suffix(s)))
      .unwrap_or_else(|| {
        if is_request {
          REQUEST_BODY_SUFFIX.to_string()
        } else {
          format!("{RESPONSE_PREFIX}{context}")
        }
      })
  }

  fn constrained_values_to_variants(&self) -> impl Iterator<Item = VariantDef> {
    let descriptions = self.extract_enum_descriptions();
    let enum_variants = self.enum_values.iter().enumerate().filter_map(move |(index, value)| {
      Some(
        VariantDef::builder()
          .value(value)?
          .docs(Documentation::from_optional(descriptions.get(index)))
          .content(VariantContent::Unit)
          .build(),
      )
    });

    let const_variant = self
      .const_value
      .as_ref()
      .filter(|_| self.enum_values.is_empty())
      .and_then(|value| NormalizedVariant::try_from(value).ok())
      .map(|normalized| {
        VariantDef::builder()
          .normalized(normalized)
          .content(VariantContent::Unit)
          .schema(self)
          .build()
      });

    enum_variants.chain(const_variant)
  }

  fn extract_enum_entries(&self, spec: &Spec) -> Vec<VariantDef> {
    if self.is_constrained() {
      return self.constrained_values_to_variants().collect();
    }

    let resolved_variants = self.union_variants().resolve_all(spec).collect::<Vec<_>>();

    if !resolved_variants.iter().all(is_enum_like_variant) {
      return vec![];
    }

    resolved_variants
      .iter()
      .flat_map(SchemaExt::constrained_values_to_variants)
      .unique_by(|v| v.serde_name().to_string())
      .collect()
  }

  fn extract_enum_descriptions(&self) -> Vec<String> {
    const SUPPORTED_KEYS: [&str; 3] = [
      "enum-descriptions",
      "speakeasy-enum-descriptions",
      "google-enum-descriptions",
    ];

    SUPPORTED_KEYS
      .into_iter()
      .find_map(|key| self.extensions.get(key)?.as_array())
      .into_iter()
      .flatten()
      .filter_map(serde_json::Value::as_str)
      .map(str::to_string)
      .collect()
  }
}

/// Returns `true` if a resolved union variant can participate in a value enum.
///
/// A union is only representable as a value enum when every non-null variant
/// contributes discrete values: an explicit `enum`, a `const`, an unconstrained
/// (freeform) string for non-exhaustive enums, or `null`. Structural variants such as
/// objects, arrays, or references to structs disqualify the whole union, since
/// its set of values cannot be enumerated.
fn is_enum_like_variant(schema: &ObjectSchema) -> bool {
  schema.is_null() || schema.is_string_type() || schema.is_constrained()
}

pub fn variant_is_nullable(variant: &Schema, spec: &Spec) -> bool {
  variant
    .resolve_object(spec)
    .is_ok_and(|schema| schema.is_nullable_object())
}

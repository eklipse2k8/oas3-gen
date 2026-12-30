use std::{iter::successors, mem};

use indexmap::{IndexMap, IndexSet};
use oas3::{
  Map, Spec,
  spec::{
    BooleanSchema, Callback, Components, Discriminator, Encoding, Header, MediaType, ObjectOrReference, ObjectSchema,
    Operation, Parameter, PathItem, Ref, RequestBody, Response, Schema,
  },
};
use percent_encoding::percent_decode_str;

use super::spec::{PointerBuf, escape_pointer_segment, unescape_pointer_segment};
use crate::generator::metrics::{GenerationStats, GenerationWarning};

const SCHEMA_PREFIX: &str = "#/components/schemas/";

/// Parses a schema `$ref` path and extracts the referenced schema name.
///
/// Returns the schema name if the path references a valid internal component
/// (i.e., paths starting with `#/components`). Returns `None` for external
/// references or invalid paths.
///
/// In OpenAPI specifications, the `$ref` keyword uses JSON Pointer syntax
/// to reference reusable components. Internal references within the same
/// document use the `#/components/` prefix followed by the component type and
/// name (e.g., `#/components/schemas/User`).
pub fn parse_schema_ref_path(ref_path: &str) -> Option<String> {
  if !ref_path.starts_with("#/components") {
    return None;
  }

  match ref_path.parse::<Ref>() {
    Ok(component) => Some(component.name),
    Err(_) => None,
  }
}

/// The component that `name` stands for once components that are only a `$ref` to another are
/// followed.
pub fn alias_target(schemas: &Map<String, Schema>, name: &str) -> String {
  let next = |name: &String| {
    let target = schemas.get(name)?.schema_ref_name()?;
    schemas.contains_key(&target).then_some(target)
  };
  successors(Some(name.to_string()), next)
    .take(schemas.len() + 1)
    .last()
    .unwrap_or_default()
}

/// Extracts the schema name from a schema reference.
///
/// Returns [`Some`] with the schema name if the object is a reference
/// ([`ObjectOrReference::Ref`]) to an internal component. Returns [`None`]
/// if the object is an inline schema ([`ObjectOrReference::Object`]) or if
/// the reference points to an external document.
pub trait SchemaRefName {
  fn schema_ref_name(&self) -> Option<String>;
}

impl SchemaRefName for Schema {
  fn schema_ref_name(&self) -> Option<String> {
    match self {
      Schema::Object(schema_ref) => schema_ref.schema_ref_name(),
      Schema::Boolean(_) => None,
    }
  }
}

impl SchemaRefName for ObjectOrReference<ObjectSchema> {
  fn schema_ref_name(&self) -> Option<String> {
    match self {
      ObjectOrReference::Ref { ref_path, .. } => parse_schema_ref_path(ref_path),
      ObjectOrReference::Object(_) => None,
    }
  }
}

/// Decomposes a [`Schema`] into its inline object or `$ref` path without forcing the caller
/// through the nested `Schema::Object(Box<ObjectOrReference<_>>)` shape that `oas3` exposes.
pub trait SchemaInspect {
  /// Returns the inline [`ObjectSchema`] when this schema is a `Schema::Object`
  /// holding an `ObjectOrReference::Object`. Returns `None` for boolean schemas
  /// and `$ref` references.
  fn as_inline(&self) -> Option<&ObjectSchema>;

  /// Returns the `$ref` path when this schema is a `Schema::Object` holding an
  /// `ObjectOrReference::Ref`. Returns `None` for boolean and inline schemas.
  fn ref_path(&self) -> Option<&str>;
}

impl SchemaInspect for Schema {
  fn as_inline(&self) -> Option<&ObjectSchema> {
    let Schema::Object(obj_ref) = self else {
      return None;
    };
    match obj_ref.as_ref() {
      ObjectOrReference::Object(schema) => Some(schema),
      ObjectOrReference::Ref { .. } => None,
    }
  }

  fn ref_path(&self) -> Option<&str> {
    let Schema::Object(obj_ref) = self else {
      return None;
    };
    match obj_ref.as_ref() {
      ObjectOrReference::Ref { ref_path, .. } => Some(ref_path),
      ObjectOrReference::Object(_) => None,
    }
  }
}

impl SchemaInspect for ObjectOrReference<ObjectSchema> {
  fn as_inline(&self) -> Option<&ObjectSchema> {
    match self {
      ObjectOrReference::Object(schema) => Some(schema),
      ObjectOrReference::Ref { .. } => None,
    }
  }

  fn ref_path(&self) -> Option<&str> {
    match self {
      ObjectOrReference::Ref { ref_path, .. } => Some(ref_path),
      ObjectOrReference::Object(_) => None,
    }
  }
}

/// Extracts a union fingerprint from a slice of schema references.
///
/// Collects named schema references in declaration order for union deduplication.
/// This is used to identify union types (oneOf/anyOf) that share the same ordered variants.
pub fn extract_union_fingerprint<T: SchemaRefName>(variants: &[T]) -> UnionFingerprint {
  variants
    .iter()
    .filter_map(SchemaRefName::schema_ref_name)
    .collect::<IndexSet<_>>()
    .into_iter()
    .collect()
}

pub type SchemaMap = IndexMap<String, ObjectSchema>;
pub type SchemaSet = IndexSet<String>;
pub type UnionFingerprint = Vec<String>;

/// Maps union type fingerprints to generated type names.
///
/// Union types (e.g., `oneOf` or `anyOf` in OpenAPI) that contain the same ordered sequence of
/// schema references are identified by a fingerprint. This type maps those
/// fingerprints to stable names while preserving declaration order semantics.
pub type UnionFingerprints = IndexMap<UnionFingerprint, String>;

/// Builds union fingerprints from a collection of schemas.
///
/// Scans all schemas for `oneOf` and `anyOf` compositions and creates a mapping
/// from the ordered referenced schema names to the parent schema name. This enables
/// deduplication of union types that share the same ordered variants.
///
/// Only unions with 2 or more named references are included.
pub fn build_union_fingerprints(schemas: &SchemaMap) -> UnionFingerprints {
  let mut fingerprints = UnionFingerprints::new();
  for (name, schema) in schemas {
    for variants in [&schema.one_of, &schema.any_of] {
      let refs = extract_union_fingerprint(variants);
      if refs.len() >= 2 {
        fingerprints.insert(refs, name.clone());
      }
    }
  }
  fingerprints
}

/// Resolve local schema paths against the document's keys without renaming components.
/// Only schema-bearing fields are visited. Examples and extensions are data.
pub(crate) fn resolve_schema_refs(source: &Spec, stats: &mut GenerationStats) -> Spec {
  let mut spec = source.clone();
  let mut refs = SchemaRefs {
    schemas: source.components.as_ref().map(|c| &c.schemas),
    pointer: PointerBuf::default(),
    stats,
  };
  refs.field("paths", &mut spec.paths);
  refs.field("webhooks", &mut spec.webhooks);
  refs.field("components", &mut spec.components);
  spec
}

struct SchemaRefs<'a> {
  schemas: Option<&'a Map<String, Schema>>,
  pointer: PointerBuf,
  stats: &'a mut GenerationStats,
}

impl SchemaRefs<'_> {
  fn field(&mut self, key: &str, value: &mut impl ResolveRefs) {
    let mark = self.pointer.push(key);
    value.resolve_refs(self);
    self.pointer.truncate(mark);
  }

  /// Resolve a discriminator's bare name or a local schema path. Literal keys take
  /// precedence over URI and JSON pointer escapes.
  fn resolve(&self, path: &mut String) -> Result<(), String> {
    let exists = |key: &str| self.schemas.is_some_and(|schemas| schemas.contains_key(key));
    let Some(key) = path.strip_prefix(SCHEMA_PREFIX) else {
      if !exists(path) {
        return Err(mem::take(path));
      }
      path.insert_str(0, SCHEMA_PREFIX);
      return Ok(());
    };
    if exists(key) {
      return Ok(());
    }
    if key.contains('/') {
      return Err(mem::take(path));
    }
    let decoded = unescape_pointer_segment(&percent_decode_str(key).decode_utf8_lossy());
    if !exists(&decoded) {
      return Err(decoded);
    }
    path.truncate(SCHEMA_PREFIX.len());
    path.push_str(&decoded);
    Ok(())
  }

  /// Keep warning indices in document order, then put missing branches last.
  fn union(&mut self, key: &str, variants: &mut Vec<Schema>) {
    let mark = self.pointer.push(key);
    let mut index = 0;
    variants.retain_mut(|variant| {
      let saved = self.pointer.push_index(index);
      index += 1;
      let reference = variant.ref_path().is_some();
      variant.resolve_refs(self);
      self.pointer.truncate(saved);
      !reference || variant.ref_path().is_some()
    });
    self.pointer.truncate(mark);
    variants.resize_with(index, || Schema::Boolean(BooleanSchema(true)));
  }
}

trait ResolveRefs {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs);
}

impl<T: ResolveRefs> ResolveRefs for Option<T> {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    if let Some(value) = self {
      value.resolve_refs(refs);
    }
  }
}

impl<T: ResolveRefs> ResolveRefs for ObjectOrReference<T> {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    if let Self::Object(value) = self {
      value.resolve_refs(refs);
    }
  }
}

impl<T: ResolveRefs> ResolveRefs for Map<String, T> {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    for (name, value) in self {
      refs.field(name, value);
    }
  }
}

impl<T: ResolveRefs> ResolveRefs for Vec<T> {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    for (index, value) in self.iter_mut().enumerate() {
      let mark = refs.pointer.push_index(index);
      value.resolve_refs(refs);
      refs.pointer.truncate(mark);
    }
  }
}

impl ResolveRefs for Schema {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    let Self::Object(object) = self else { return };
    match object.as_mut() {
      ObjectOrReference::Object(schema) => {
        refs.field("allOf", &mut schema.all_of);
        refs.union("anyOf", &mut schema.any_of);
        refs.union("oneOf", &mut schema.one_of);
        if let Some(items) = schema.items.as_deref_mut() {
          refs.field("items", items);
        }
        refs.field("prefixItems", &mut schema.prefix_items);
        refs.field("properties", &mut schema.properties);
        refs.field("additionalProperties", &mut schema.additional_properties);
        refs.field("discriminator", &mut schema.discriminator);
      }
      ObjectOrReference::Ref { ref_path, .. } => {
        if ref_path
          .strip_prefix(SCHEMA_PREFIX)
          .is_some_and(|key| !key.contains('/'))
          && let Err(target) = refs.resolve(ref_path)
        {
          refs.stats.record_warning(GenerationWarning::UnresolvedSchemaRef {
            location: refs.pointer.as_str().to_owned(),
            target,
          });
          *self = Self::Boolean(BooleanSchema(true));
        }
      }
    }
  }
}

impl ResolveRefs for Discriminator {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    let Some(mapping) = &mut self.mapping else { return };
    for (tag, mut target) in mem::take(mapping) {
      match refs.resolve(&mut target) {
        Ok(()) => {
          mapping.insert(tag, target);
        }
        Err(target) => refs.stats.record_warning(GenerationWarning::UnresolvedSchemaMapping {
          location: format!("{}/mapping/{}", refs.pointer.as_str(), escape_pointer_segment(&tag)),
          target,
        }),
      }
    }
  }
}

impl ResolveRefs for Callback {
  fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
    self.paths.resolve_refs(refs);
  }
}

macro_rules! schema_fields {
  ($($part:ty { $($key:literal: $field:ident),+ $(,)? })+) => {
    $(
      impl ResolveRefs for $part {
        fn resolve_refs(&mut self, refs: &mut SchemaRefs) {
          $(refs.field($key, &mut self.$field);)+
        }
      }
    )+
  };
}

schema_fields! {
  Components {
    "schemas": schemas,
    "responses": responses,
    "parameters": parameters,
    "requestBodies": request_bodies,
    "headers": headers,
    "pathItems": path_items,
    "callbacks": callbacks,
  }
  PathItem {
    "parameters": parameters,
    "get": get,
    "put": put,
    "post": post,
    "delete": delete,
    "options": options,
    "head": head,
    "patch": patch,
    "trace": trace,
  }
  Operation {
    "parameters": parameters,
    "requestBody": request_body,
    "responses": responses,
    "callbacks": callbacks,
  }
  Parameter { "schema": schema, "content": content }
  Header { "schema": schema, "content": content }
  RequestBody { "content": content }
  Response { "headers": headers, "content": content }
  MediaType { "schema": schema, "encoding": encoding }
  Encoding { "headers": headers }
}

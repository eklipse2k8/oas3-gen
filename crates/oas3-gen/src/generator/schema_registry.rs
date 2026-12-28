use std::collections::{BTreeMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use oas3::{
  Spec,
  spec::{Discriminator, ObjectSchema, Schema, SchemaTypeSet},
};
use petgraph::{algo::kosaraju_scc, graphmap::DiGraphMap};

use crate::{
  generator::{
    ast::TypeRef,
    metrics::{GenerationStats, GenerationWarning},
    naming::{
      identifiers::to_rust_type_name,
      name_index::{ScanResult, TypeNameIndex},
    },
    operation_registry::{OperationEntry, OperationRegistry},
  },
  utils::{
    HeadersExt as _, SchemaExt, SchemaInspect, SchemaMap, SchemaRefName, SchemaResolveExt, SchemaSet,
    UnionFingerprints, alias_target, extract_union_fingerprint, parse_schema_ref_path, refs::resolve_schema_refs,
    schema_ext::SchemaExtIters,
  },
};

/// How a payload struct represents its discriminator across all the unions that use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscriminatorMapping {
  /// Every mapping selects the payload with the same field and value.
  Fixed { field_name: String, field_value: String },
  /// The wire value depends on the declaring union or the input.
  Variable,
}

/// A flattened schema resulting from merging inheritance hierarchies.
///
/// OpenAPI schemas may use `allOf` to compose types from multiple parent schemas.
/// This structure represents the final merged result with all inherited properties
/// resolved and combined.
#[derive(Debug, Clone)]
pub struct MergedSchema {
  /// The merged schema containing all properties from the hierarchy.
  pub schema: ObjectSchema,
  /// The parent schema name if this schema participates in a discriminated union.
  pub discriminator_parent: Option<String>,
}

/// Accumulates properties during schema inheritance merging.
///
/// Used internally to progressively combine properties, required fields, and
/// discriminators from parent schemas when flattening `allOf` hierarchies.
#[derive(Default)]
struct MergeAccumulator {
  properties: IndexMap<String, Schema>,
  required: IndexSet<String>,
  discriminator: Option<Discriminator>,
  schema_type: Option<SchemaTypeSet>,
  additional_properties: Option<Schema>,
  discriminator_parent: Option<String>,
}

impl MergeAccumulator {
  /// Merges all fields from the source schema into the accumulator.
  ///
  /// Properties are overwritten, required fields are extended, and
  /// discriminator/type information is preserved from the source.
  fn merge_from(&mut self, source: &ObjectSchema) {
    for (name, prop) in &source.properties {
      self.properties.insert(name.clone(), prop.clone());
    }
    self.required.extend(source.required.iter().cloned());
    if source.discriminator.is_some() {
      self.discriminator.clone_from(&source.discriminator);
    }
    if source.schema_type.is_some() {
      self.schema_type.clone_from(&source.schema_type);
    }
    if self.additional_properties.is_none() && source.additional_properties.is_some() {
      self.additional_properties.clone_from(&source.additional_properties);
    }
  }

  /// Merges optional fields from the source schema into the accumulator.
  ///
  /// Properties are only added if they do not already exist, making this
  /// suitable for `anyOf` composition where fields may be optional.
  fn merge_optional_from(&mut self, source: &ObjectSchema) {
    for (name, prop) in &source.properties {
      self.properties.entry(name.clone()).or_insert_with(|| prop.clone());
    }
  }

  /// Produces a merged schema from the accumulated state.
  ///
  /// Combines the accumulated properties and metadata into a final
  /// [`ObjectSchema`], preserving the base schema's identity while
  /// replacing its properties with the merged set.
  fn into_schema(self, base: &ObjectSchema) -> ObjectSchema {
    let mut result = base.clone();
    result.properties = self.properties.into_iter().collect();
    result.required = self.required.into_iter().collect();
    result.discriminator = self.discriminator;
    if self.schema_type.is_some() {
      result.schema_type = self.schema_type;
    }
    result.all_of.clear();
    if result.additional_properties.is_none() {
      result.additional_properties = self.additional_properties;
    }
    result
  }
}

#[derive(Debug)]
pub struct SchemaRegistry {
  schemas: SchemaMap,
  component_names: BTreeMap<String, String>,
  merged_schemas: IndexMap<String, MergedSchema>,
  discriminator_parents: IndexMap<String, String>,
  dependencies: IndexMap<String, SchemaSet>,
  cyclic_schemas: SchemaSet,
  discriminator_cache: IndexMap<String, DiscriminatorMapping>,
  inheritance_depths: IndexMap<String, usize>,
  spec: Spec,
}

impl SchemaRegistry {
  /// Creates a new schema registry from an OpenAPI specification.
  ///
  /// Resolves all schema references in `components.schemas` and populates
  /// the registry with raw schema definitions. Records warnings for any
  /// schemas that fail to resolve.
  ///
  /// The returned registry requires initialization via [`initialize`]
  /// before being used for code generation.
  ///
  /// [`initialize`]: SchemaRegistry::initialize
  pub fn new(spec: &Spec, stats: &mut GenerationStats) -> Self {
    let spec = resolve_schema_refs(spec, stats);
    let mut schemas = SchemaMap::new();

    if let Some(components) = &spec.components {
      for (name, schema_ref) in &components.schemas {
        match schema_ref.resolve_object(&spec) {
          Ok(schema) => {
            schemas.insert(name.clone(), schema);
          }
          Err(error) => {
            stats.record_warning(GenerationWarning::SchemaConversionFailed {
              schema_name: name.clone(),
              error: error.to_string(),
            });
          }
        }
      }
    }

    let mut registry = Self {
      component_names: TypeNameIndex::component_names(&schemas),
      schemas,
      merged_schemas: IndexMap::new(),
      discriminator_parents: IndexMap::new(),
      dependencies: IndexMap::new(),
      cyclic_schemas: SchemaSet::new(),
      discriminator_cache: IndexMap::new(),
      inheritance_depths: IndexMap::new(),
      spec,
    };
    registry.build_discriminator_cache(stats);
    registry
  }

  /// Fully initializes the registry for code generation.
  ///
  /// Builds the dependency graph, detects cycles, and optionally computes
  /// which schemas are reachable from API operations. This method must be
  /// called after construction and before the registry is used for
  /// type resolution.
  ///
  /// Returns a tuple containing:
  /// - A list of detected dependency cycles (each cycle is a list of schema names)
  /// - An optional set of reachable schema names (if `include_all` is false)
  pub fn initialize(
    &mut self,
    operation_registry: &OperationRegistry,
    include_all: bool,
    union_fingerprints: &UnionFingerprints,
  ) -> (Vec<Vec<String>>, Option<SchemaSet>) {
    self.build_dependencies(union_fingerprints);
    let cycle_details = self.detect_cycles();
    let reachable = if include_all {
      None
    } else {
      Some(self.reachable(operation_registry, union_fingerprints))
    };
    (cycle_details, reachable)
  }

  /// Returns a reference to the OpenAPI specification.
  pub fn spec(&self) -> &Spec {
    &self.spec
  }

  /// The name to use for a definition when two component keys would emit the same Rust type.
  pub fn definition_name<'a>(&'a self, name: &'a str) -> &'a str {
    self.component_names.get(name).map_or(name, String::as_str)
  }

  /// The Rust identifier for a component, independent of the document key used for lookup.
  pub fn rust_name(&self, name: &str) -> String {
    to_rust_type_name(self.definition_name(name))
  }

  /// Returns a raw schema by name.
  ///
  /// Returns the original schema as defined in the OpenAPI specification,
  /// without any inheritance flattening applied.
  pub fn get(&self, name: &str) -> Option<&ObjectSchema> {
    self.schemas.get(name)
  }

  /// Returns whether a schema with the given name exists in the registry.
  pub fn contains(&self, name: &str) -> bool {
    self.schemas.contains_key(name)
  }

  /// Returns all schema names in the registry.
  ///
  /// Returns a vector of references to the names of all schemas defined
  /// in the OpenAPI specification.
  pub fn keys(&self) -> Vec<&String> {
    self.schemas.keys().collect()
  }

  /// Returns all raw schemas in the registry.
  ///
  /// Provides access to the underlying map of schema names to their
  /// original [`ObjectSchema`] definitions.
  pub fn schemas(&self) -> &SchemaMap {
    &self.schemas
  }

  /// Returns the merged schema for a given name.
  ///
  /// Returns the flattened version of the schema with all `all_of`
  /// inheritance resolved, if it exists.
  pub fn merged(&self, name: &str) -> Option<&MergedSchema> {
    self.merged_schemas.get(name)
  }

  /// Returns the best available schema for a given name.
  ///
  /// Returns the merged schema if available; otherwise returns the
  /// raw schema definition. This is the primary method for retrieving
  /// schema definitions for code generation.
  pub fn resolved(&self, name: &str) -> Option<&ObjectSchema> {
    self.merged(name).map(|m| &m.schema).or_else(|| self.schemas.get(name))
  }

  /// Returns the discriminator parent for a schema.
  ///
  /// For schemas that are variants of discriminated unions, returns
  /// the name of the parent schema that serves as the polymorphic base.
  pub fn parent(&self, name: &str) -> Option<&str> {
    self.discriminator_parents.get(name).map(String::as_str)
  }

  /// Returns how the payload handles the tag values that select it.
  pub fn mapping(&self, schema_name: &str) -> Option<&DiscriminatorMapping> {
    self.discriminator_cache.get(&self.alias_target(schema_name))
  }

  /// Returns the component schema that each value in a discriminator's `mapping` selects, in
  /// mapping order. A value that names no component schema is left out.
  pub fn mapping_targets(discriminator: &Discriminator) -> IndexMap<String, String> {
    discriminator
      .mapping
      .iter()
      .flatten()
      .filter_map(|(value, target)| Some((value.clone(), parse_schema_ref_path(target)?)))
      .collect()
  }

  /// Returns the component that `name` stands for once components that are only a `$ref` to
  /// another are followed.
  pub fn alias_target(&self, name: &str) -> String {
    self.spec.components.as_ref().map_or_else(
      || name.to_string(),
      |components| alias_target(&components.schemas, name),
    )
  }

  /// Returns the component schemas that the enum generated for a polymorphic base
  /// dispatches to, in mapping order.
  ///
  /// The result is empty for a schema that isn't a base, for a union, and for the
  /// child of another base, none of which are generated as a base enum.
  pub fn subtypes(&self, name: &str) -> SchemaSet {
    let is_union = self
      .get(name)
      .is_some_and(|schema| schema.has_union() && !schema.has_intersection());
    if is_union || self.parent(name).is_some() {
      return SchemaSet::new();
    }

    self
      .resolved(name)
      .filter(|schema| schema.is_discriminated_base_type())
      .and_then(|schema| schema.discriminator.as_ref())
      .map(Self::mapping_targets)
      .into_iter()
      .flat_map(IndexMap::into_values)
      .filter(|subtype| self.contains(subtype))
      .collect()
  }

  /// Checks if a schema participates in a dependency cycle.
  pub fn is_cyclic(&self, schema_name: &str) -> bool {
    self.cyclic_schemas.contains(schema_name)
  }

  /// Whether `schema_name` depends on `target` through a chain of references, counting
  /// `target` itself.
  pub fn reaches(&self, schema_name: &str, target: &str) -> bool {
    let mut pending = vec![schema_name];
    let mut visited = HashSet::new();
    while let Some(name) = pending.pop() {
      if name == target {
        return true;
      }
      if visited.insert(name)
        && let Some(dependencies) = self.dependencies.get(name)
      {
        pending.extend(dependencies.iter().map(String::as_str));
      }
    }
    false
  }

  /// Creates a type reference for a named schema, applying `Box` wrapping if the
  /// schema participates in a dependency cycle.
  pub fn type_ref(&self, schema_name: &str) -> TypeRef {
    let mut type_ref = TypeRef::new(self.rust_name(schema_name));
    if self.is_cyclic(schema_name) {
      type_ref = type_ref.with_boxed();
    }
    type_ref
  }

  /// Flattens an `all_of` inheritance hierarchy into a single schema.
  ///
  /// Returns the merged schema containing all properties from the
  /// schema and its parent schemas.
  pub fn merge_all_of(&self, schema: &ObjectSchema) -> ObjectSchema {
    self.merge_schema(schema).schema
  }

  /// Recursively merges inline schemas with `all_of` composition.
  ///
  /// Similar to [`merge_all_of`] but specifically designed for inline
  /// (anonymous) schemas that may contain nested references. Recursively
  /// resolves and merges all referenced schemas.
  ///
  /// Returns an error if schema resolution fails for any reference.
  pub fn merge_inline(&self, schema: &ObjectSchema) -> anyhow::Result<ObjectSchema> {
    if schema.all_of.is_empty() {
      return Ok(schema.clone());
    }

    let mut acc = MergeAccumulator::default();

    for all_of_ref in &schema.all_of {
      if let Some(ref_path) = all_of_ref.ref_path() {
        if let Some(name) = parse_schema_ref_path(ref_path)
          && let Some(merged) = self.merged_schemas.get(&name)
        {
          acc.merge_from(&merged.schema);
          continue;
        }
        let resolved = all_of_ref
          .resolve_object(&self.spec)
          .map_err(|e| anyhow::anyhow!("Schema resolution failed for inline allOf reference: {e}"))?;
        acc.merge_from(&resolved);
      } else if let Some(inline) = all_of_ref.as_inline() {
        let inner_merged = self.merge_inline(inline)?;
        acc.merge_from(&inner_merged);
      } else {
        let inline = all_of_ref.resolve_object(&self.spec)?;
        let inner_merged = self.merge_inline(&inline)?;
        acc.merge_from(&inner_merged);
      }
    }

    acc.merge_from(schema);

    if acc.additional_properties.is_none() {
      acc.additional_properties.clone_from(&schema.additional_properties);
    }

    Ok(acc.into_schema(schema))
  }

  /// Recursively collects all named schema references from a schema.
  ///
  /// Traverses properties, composition keywords (`all_of`, `one_of`, `any_of`),
  /// array and tuple items, and inline objects to identify every schema that the
  /// given schema depends on.
  ///
  /// Union fingerprints are used to identify named union types that may
  /// be referenced via `one_of` or `any_of` composition.
  #[allow(clippy::self_only_used_in_recursion)]
  pub fn collect(&self, schema: &ObjectSchema, union_fingerprints: &UnionFingerprints) -> SchemaSet {
    let nested = schema
      .properties
      .values()
      .chain(schema.union_variants())
      .chain(&schema.all_of)
      .chain(schema.items.as_deref())
      .chain(&schema.prefix_items)
      .chain(&schema.additional_properties);
    let named_unions = [&schema.one_of, &schema.any_of]
      .into_iter()
      .filter_map(|variants| union_fingerprints.get(&extract_union_fingerprint(variants)));

    nested
      .flat_map(|schema_ref| self.collect_ref(schema_ref, union_fingerprints))
      .chain(named_unions.cloned())
      .collect()
  }

  /// Collects named references from a schema reference.
  ///
  /// If the reference points to a named schema, returns that name.
  /// If it contains an inline object, recursively collects references
  /// from within that object.
  pub fn collect_ref(&self, schema_ref: &Schema, union_fingerprints: &UnionFingerprints) -> SchemaSet {
    let mut refs = SchemaSet::new();
    if let Some(ref_name) = schema_ref.schema_ref_name() {
      refs.insert(ref_name);
    }
    if let Some(inline) = schema_ref.as_inline() {
      refs.extend(self.collect(inline, union_fingerprints));
    }
    refs
  }

  /// Detects cycles in the schema dependency graph.
  ///
  /// Uses Kosaraju's algorithm to find strongly connected components
  /// in the dependency graph. Any component with more than one node or
  /// a self-loop represents a cycle.
  ///
  /// Updates the internal `cyclic_schemas` set with all schemas
  /// participating in cycles.
  ///
  /// Returns a list of detected cycles, where each cycle is a list
  /// of schema names involved in that cycle.
  pub fn detect_cycles(&mut self) -> Vec<Vec<String>> {
    let mut graph = DiGraphMap::<&str, ()>::new();
    for (node, deps) in &self.dependencies {
      graph.add_node(node.as_str());
      for dep in deps {
        graph.add_edge(node.as_str(), dep.as_str(), ());
      }
    }

    let cycles: Vec<Vec<String>> = kosaraju_scc(&graph)
      .into_iter()
      .filter(|scc| scc.len() > 1 || graph.contains_edge(scc[0], scc[0]))
      .map(|scc| scc.into_iter().map(String::from).collect())
      .collect();

    self.cyclic_schemas.extend(cycles.iter().flatten().cloned());
    cycles
  }

  /// Determines which schemas are reachable from API operations.
  ///
  /// Performs a depth-first search starting from schemas referenced
  /// in operation parameters, request bodies, and responses. Returns
  /// the complete set of schemas that are transitively reachable.
  ///
  /// Using a polymorphic base as a type also reaches its subtypes, since
  /// a value can be any of them. Inheriting from the base doesn't, so a
  /// child never pulls in its siblings.
  ///
  /// Unreachable schemas can be excluded from code generation to
  /// reduce output size.
  pub fn reachable(&self, operation_registry: &OperationRegistry, union_fingerprints: &UnionFingerprints) -> SchemaSet {
    let mut pending = operation_registry
      .operations()
      .flat_map(|entry| self.collect_refs_from_operation(entry, union_fingerprints))
      .map(|name| (name, true))
      .collect::<Vec<_>>();
    let mut reached = SchemaSet::new();
    let mut expanded = HashSet::new();
    while let Some((name, as_type)) = pending.pop() {
      let Some(dependencies) = self.dependencies.get(&name) else {
        continue;
      };
      if as_type && expanded.insert(name.clone()) {
        pending.extend(self.subtypes(&name).into_iter().map(|subtype| (subtype, true)));
      }
      if reached.insert(name.clone()) {
        let parents = self.inherited_only(&name, union_fingerprints);
        pending.extend(dependencies.iter().map(|dep| (dep.clone(), !parents.contains(dep))));
      }
    }
    reached
  }

  /// Returns the components that a component inherits from without using them as a type.
  ///
  /// A parent that the merged schema also uses as a type, such as a `Pet` whose
  /// `friend` is a `Pet`, is left out.
  fn inherited_only(&self, name: &str, union_fingerprints: &UnionFingerprints) -> SchemaSet {
    let parents = self.get(name).map(Self::parents).unwrap_or_default();
    if parents.is_empty() {
      return parents;
    }

    let types = self
      .resolved(name)
      .map(|schema| self.collect(schema, union_fingerprints))
      .unwrap_or_default();
    parents.difference(&types).cloned().collect()
  }

  /// Returns the components a schema inherits from, directly or in an inline `allOf` member.
  fn parents(schema: &ObjectSchema) -> SchemaSet {
    schema
      .all_of
      .iter()
      .flat_map(|member| match member.as_inline() {
        Some(inline) => Self::parents(inline),
        None => member.schema_ref_name().into_iter().collect(),
      })
      .collect()
  }

  /// Computes final Rust names for all schemas and their variants.
  ///
  /// Delegates to [`TypeNameIndex`] to handle name collision resolution,
  /// case conversion, and variant naming for discriminated unions.
  pub fn scan_and_compute_names(&self) -> anyhow::Result<ScanResult> {
    let index = TypeNameIndex::new(self);
    index.scan_and_compute_names()
  }

  /// Builds the complete dependency graph and merges inheritance hierarchies.
  ///
  /// Computes dependencies for all schemas, determines inheritance depths,
  /// and creates merged schemas by flattening `all_of` hierarchies.
  /// Also builds the discriminator parent mappings for polymorphic types.
  pub fn build_dependencies(&mut self, union_fingerprints: &UnionFingerprints) {
    for (name, schema) in &self.schemas {
      self
        .dependencies
        .insert(name.clone(), self.collect(schema, union_fingerprints));
    }

    self.compute_inheritance_depths();
    self.build_merged_schemas();
    self.build_discriminator_parents();
  }

  /// Computes inheritance depths for all schemas.
  ///
  /// Determines how deep each schema is in its `all_of` inheritance chain.
  /// Schemas with no parents have depth 0; children have depth equal to
  /// the maximum parent depth plus one. Results are memoized to avoid
  /// redundant computation in deep hierarchies.
  fn compute_inheritance_depths(&mut self) {
    fn compute_depth(registry: &mut SchemaRegistry, name: &str) -> usize {
      if let Some(&depth) = registry.inheritance_depths.get(name) {
        return depth;
      }

      let parent_names = registry
        .schemas
        .get(name)
        .map(|s| {
          s.all_of
            .iter()
            .filter_map(SchemaRefName::schema_ref_name)
            .collect::<Vec<_>>()
        })
        .unwrap_or_default();

      let depth = if parent_names.is_empty() {
        0
      } else {
        parent_names
          .iter()
          .map(|p| compute_depth(registry, p))
          .max()
          .unwrap_or(0)
          + 1
      };

      registry.inheritance_depths.insert(name.to_string(), depth);
      depth
    }

    let names = self.schemas.keys().cloned().collect::<Vec<_>>();
    for name in names {
      compute_depth(self, &name);
    }
  }

  /// Creates merged schemas by flattening all inheritance hierarchies.
  ///
  /// Processes schemas in order of increasing inheritance depth, ensuring
  /// parent schemas are merged before their children. For each schema with
  /// `all_of` references, combines properties from all parents into a
  /// single flattened schema definition.
  fn build_merged_schemas(&mut self) {
    let mut depth_ordered_names = self.schemas.keys().cloned().collect::<Vec<_>>();
    depth_ordered_names.sort_by_key(|name| self.inheritance_depths.get(name).copied().unwrap_or(0));

    for name in depth_ordered_names {
      let Some(schema) = self.schemas.get(&name).cloned() else {
        continue;
      };
      let merged = self.merge_schema(&schema);
      self.merged_schemas.insert(name, merged);
    }
  }

  /// Resolves a schema reference to its underlying schema definition.
  ///
  /// For references (`$ref`), looks up the merged schema first, falling
  /// back to the raw schema if no merged version exists. For inline objects,
  /// returns the object directly.
  fn resolve_schema_ref<'a>(&'a self, schema_ref: &'a Schema) -> Option<&'a ObjectSchema> {
    if let Some(ref_path) = schema_ref.ref_path() {
      return self.resolved(&parse_schema_ref_path(ref_path)?);
    }
    schema_ref.as_inline()
  }

  /// Searches for `additionalProperties` in a schema's inheritance chain.
  ///
  /// Traverses the `all_of` references and returns the first
  /// `additionalProperties` definition found in a parent schema.
  fn find_additional_properties(&self, schema: &ObjectSchema) -> Option<Schema> {
    schema
      .all_of
      .iter()
      .resolve_all(&self.spec)
      .find_map(|parent| parent.additional_properties.clone())
  }

  /// A payload can supply a fixed tag only if all its mappings agree. A union
  /// that leaves a branch to its own tags also needs the field's actual value.
  fn build_discriminator_cache(&mut self, stats: &mut GenerationStats) {
    let mut mappings = IndexMap::new();
    let mut implicit = HashSet::new();
    for (name, schema) in &self.schemas {
      let Some(discriminator) = &schema.discriminator else {
        continue;
      };
      let property = &discriminator.property_name;
      let targets = if discriminator.mapping.is_some() {
        Self::mapping_targets(discriminator)
      } else {
        let Some(targets) = self.implicit_targets(name, schema, property, stats) else {
          continue;
        };
        targets
      };

      let mut selected = HashSet::new();
      for (field_value, target) in targets {
        let target = self.alias_target(&target);
        selected.insert(target.clone());
        let tag = DiscriminatorMapping::Fixed {
          field_name: property.clone(),
          field_value,
        };
        mappings
          .entry(target)
          .and_modify(|prior| {
            if *prior != tag {
              *prior = DiscriminatorMapping::Variable;
            }
          })
          .or_insert(tag);
      }
      for branch in schema.union_variants().filter_map(SchemaRefName::schema_ref_name) {
        let target = self.alias_target(&branch);
        if !selected.contains(&target) {
          implicit.insert(target);
        }
      }
    }
    for (target, mapping) in &mut mappings {
      if implicit.contains(target) {
        *mapping = DiscriminatorMapping::Variable;
      }
    }
    self.discriminator_cache = mappings;
  }

  /// A union can infer a mapping when each referenced branch fixes a distinct string tag.
  fn implicit_targets(
    &self,
    parent_name: &str,
    schema: &ObjectSchema,
    property_name: &str,
    stats: &mut GenerationStats,
  ) -> Option<IndexMap<String, String>> {
    let mut warn = |reason: String| {
      stats.record_warning(GenerationWarning::DiscriminatorMappingFailed {
        schema_name: parent_name.to_owned(),
        message: format!("cannot build implicit discriminator mapping: {reason}"),
      });
    };
    let mut targets = IndexMap::new();
    for variant_name in schema.union_variants().filter_map(SchemaRefName::schema_ref_name) {
      let Some(variant_schema) = self.schemas.get(&variant_name) else {
        warn(format!("variant '{variant_name}' not found in schemas"));
        return None;
      };
      let Some(value) = Self::extract_const_discriminator_value(variant_schema, property_name) else {
        let fixed = variant_schema
          .properties
          .get(property_name)
          .and_then(Schema::as_inline)
          .is_some_and(|property| property.declared_tags().len() == 1);
        if !fixed {
          warn(format!(
            "variant '{variant_name}' has no string const value for property '{property_name}'"
          ));
        }
        return None;
      };
      if targets.contains_key(&value) {
        warn(format!("duplicate const value '{value}' on variant '{variant_name}'"));
        return None;
      }
      targets.insert(value, variant_name);
    }
    Some(targets)
  }

  /// Extracts the string `const` value from a schema's discriminator property.
  ///
  /// Returns `None` if the property doesn't exist, has no `const_value`,
  /// or the `const_value` is not a string.
  pub fn extract_const_discriminator_value(schema: &ObjectSchema, property_name: &str) -> Option<String> {
    let prop_schema = schema.properties.get(property_name)?.as_inline()?;
    prop_schema.const_value.as_ref()?.as_str().map(String::from)
  }

  /// Builds mappings from child schemas to their discriminator parents.
  ///
  /// Identifies schemas that are variants of discriminated unions and
  /// records which parent schema serves as the polymorphic base.
  fn build_discriminator_parents(&mut self) {
    self.discriminator_parents = self
      .merged_schemas
      .iter()
      .filter_map(|(child_name, merged)| {
        merged
          .discriminator_parent
          .as_ref()
          .filter(|_| self.discriminator_cache.contains_key(child_name))
          .map(|parent_name| (child_name.clone(), parent_name.clone()))
      })
      .collect();
  }

  /// Merges a schema with all its `all_of` parents.
  ///
  /// Combines properties, required fields, discriminators, and other
  /// metadata from the schema and all schemas in its `all_of` chain.
  /// Also handles `any_of` and `one_of` composition for optional fields.
  fn merge_schema(&self, schema: &ObjectSchema) -> MergedSchema {
    if schema.all_of.is_empty() {
      return MergedSchema {
        schema: schema.clone(),
        discriminator_parent: None,
      };
    }

    let mut acc = MergeAccumulator::default();

    for all_of_ref in &schema.all_of {
      if let Some(parent_name) = all_of_ref.schema_ref_name()
        && let Some(parent) = self.resolve_schema_ref(all_of_ref)
        && parent.is_discriminated_base_type()
      {
        acc.discriminator_parent = Some(parent_name.clone());
      }

      if let Some(parent) = self.resolve_schema_ref(all_of_ref) {
        acc.merge_from(parent);
      }
    }

    for schema_ref in schema.any_of.iter().chain(&schema.one_of) {
      if let Some(source) = self.resolve_schema_ref(schema_ref) {
        acc.merge_optional_from(source);
      }
    }

    acc.merge_from(schema);

    if acc.additional_properties.is_none() {
      acc.additional_properties = self.find_additional_properties(schema);
    }

    let discriminator_parent = acc.discriminator_parent.take();
    MergedSchema {
      schema: acc.into_schema(schema),
      discriminator_parent,
    }
  }

  /// Collects schema references from an operation.
  ///
  /// Scans parameters, request bodies, and responses to identify all
  /// schema references that an operation directly depends on.
  fn collect_refs_from_operation(&self, entry: &OperationEntry, union_fingerprints: &UnionFingerprints) -> SchemaSet {
    let mut refs = SchemaSet::new();

    for schema in entry.parameters.iter().filter_map(|param| param.schema.as_ref()) {
      refs.extend(self.collect_ref(schema, union_fingerprints));
    }

    let operation = &entry.operation;
    if let Some(ref request_body_ref) = operation.request_body
      && let Ok(request_body) = request_body_ref.resolve(&self.spec)
    {
      for media_type in request_body.content.values() {
        if let Some(ref schema_ref) = media_type.schema {
          refs.extend(self.collect_ref(schema_ref, union_fingerprints));
        }
      }
    }

    if let Some(ref responses) = operation.responses {
      for response_ref in responses.values() {
        if let Ok(response) = response_ref.resolve(&self.spec) {
          for (_, header) in response.headers.declared(&self.spec) {
            if let Some(schema) = &header.schema {
              refs.extend(self.collect_ref(schema, union_fingerprints));
            }
          }
          for media_type in response.content.values() {
            if let Some(ref schema_ref) = media_type.schema {
              refs.extend(self.collect_ref(schema_ref, union_fingerprints));
            }
          }
        }
      }
    }

    refs
  }
}

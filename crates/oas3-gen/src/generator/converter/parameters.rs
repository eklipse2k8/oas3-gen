use std::rc::Rc;

use indexmap::IndexMap;
use itertools::Itertools;
use oas3::spec::{Operation, Parameter, ParameterIn, ParameterStyle};

use super::fields::FieldConverter;
use crate::{
  generator::{
    ast::{
      FieldCollection as _, FieldDef, FieldNameToken, OuterAttr, ParameterLocation, ParsedPath, RustType, StructDef,
      StructKind, StructToken, TypeRef,
    },
    converter::ConverterContext,
    naming::constants::{
      COOKIE_PARAMS_FIELD, COOKIE_PARAMS_SUFFIX, HEADER_PARAMS_FIELD, HEADER_PARAMS_SUFFIX, PATH_PARAMS_FIELD,
      PATH_PARAMS_SUFFIX, QUERY_PARAMS_FIELD, QUERY_PARAMS_SUFFIX,
    },
  },
  utils::schema_ext::SchemaExtIters,
};

/// Header parameters that OpenAPI says to ignore, since the media types and the
/// security schemes describe these headers.
const IGNORED_HEADER_PARAMETERS: [&str; 3] = ["Accept", "Content-Type", "Authorization"];

/// Result of converting all parameters for an operation.
///
/// Contains main fields for the request struct, nested structs for
/// parameter groups (path, query, header), and any inline types
/// generated from parameter schemas.
#[derive(Debug, Clone)]
pub struct ConvertedParams {
  pub main_fields: Vec<FieldDef>,
  pub nested_structs: Vec<StructDef>,
  pub all_fields: Vec<FieldDef>,
  pub inline_types: Vec<RustType>,
  pub warnings: Vec<String>,
}

/// Converts OpenAPI parameters into Rust field definitions.
///
/// Groups parameters by location (path, query, header) and generates
/// nested structs for each group.
#[derive(Debug, Clone)]
pub struct ParameterConverter {
  context: Rc<ConverterContext>,
  field_converter: FieldConverter,
}

impl ParameterConverter {
  /// Creates a new parameter converter.
  pub fn new(context: &Rc<ConverterContext>) -> Self {
    Self {
      context: context.clone(),
      field_converter: FieldConverter::new(context),
    }
  }

  /// Converts all parameters for an operation.
  ///
  /// Collects parameters from both path-level and operation-level definitions,
  /// synthesizes missing path parameters, numbers names that collide within a
  /// location, and groups the fields into nested structs.
  pub fn convert_all(&self, request_name: &str, path: &str, operation: &Operation) -> anyhow::Result<ConvertedParams> {
    let mut collector = Collector::new(request_name);
    let mut fields = vec![];
    let mut inline_types = vec![];
    let mut warnings = vec![];
    let mut template_fields = Self::template_fields(path);

    for param in self.collect_parameters(path, operation) {
      let location: ParameterLocation = param.location.into();

      let parent_name = collector.parent_name(location);

      let (mut field, types) = self.convert_parameter(&param, location, parent_name, &mut warnings)?;
      inline_types.extend(types);

      if location == ParameterLocation::Path
        && let Some(template_field) = template_fields.shift_remove(&param.name)
      {
        field.name = template_field.name;
      }

      fields.push(field);
    }

    fields.extend(template_fields.into_values());

    for field in FieldConverter::number_duplicate_names(fields) {
      if let Some(location) = field.parameter_location {
        collector.insert(location, field);
      }
    }

    let (main_fields, nested_structs, all_fields) = collector.finish();

    Ok(ConvertedParams {
      main_fields,
      nested_structs,
      all_fields,
      inline_types,
      warnings,
    })
  }

  /// Collects parameters from both path-level and operation-level definitions.
  ///
  /// A parameter overrides an earlier one with the same name and location, and header names
  /// match in any case.
  /// Header parameters in [`IGNORED_HEADER_PARAMETERS`] are left out.
  fn collect_parameters(&self, path: &str, operation: &Operation) -> Vec<Parameter> {
    let spec = self.context.graph().spec();
    let path_item = spec.paths.as_ref().and_then(|p| p.get(path));
    let declared = path_item
      .into_iter()
      .flat_map(|item| &item.parameters)
      .chain(&operation.parameters);
    let mut params = vec![];

    for param in declared.resolve_all(spec) {
      params.retain(|p| !Self::is_same_parameter(p, &param));
      params.push(param);
    }

    params.retain(|param| {
      param.location != ParameterIn::Header
        || !IGNORED_HEADER_PARAMETERS
          .iter()
          .any(|name| name.eq_ignore_ascii_case(&param.name))
    });
    params
  }

  fn is_same_parameter(a: &Parameter, b: &Parameter) -> bool {
    a.location == b.location
      && if a.location == ParameterIn::Header {
        a.name.eq_ignore_ascii_case(&b.name)
      } else {
        a.name == b.name
      }
  }

  /// Creates a `String` field for each path template variable, keyed by variable name.
  ///
  /// Declared parameters take their field name from here, and variables that no parameter
  /// declares keep the field as it is. Names that collide are numbered in template order,
  /// because axum rejects a path whose operations name the same segment differently.
  fn template_fields(path: &str) -> IndexMap<String, FieldDef> {
    let fields = ParsedPath::extract_template_params(path)
      .unique()
      .map(|name| FieldDef::builder().synthesized_path_param(name).build())
      .collect::<Vec<_>>();

    FieldConverter::number_duplicate_names(fields)
      .into_iter()
      .filter_map(|field| field.original_name.clone().map(|name| (name, field)))
      .collect()
  }

  /// Converts a single OpenAPI parameter into a field definition.
  ///
  /// Resolves the parameter schema, extracts validation attributes, and
  /// applies query parameter serialization attributes (explode, style).
  fn convert_parameter(
    &self,
    param: &Parameter,
    location: ParameterLocation,
    parent_name: &str,
    warnings: &mut Vec<String>,
  ) -> anyhow::Result<(FieldDef, Vec<RustType>)> {
    let Some(schema_ref) = param.schema.as_ref() else {
      warnings.push(format!(
        "Parameter '{}' has no schema, defaulting to String",
        param.name
      ));
      let field = FieldDef::builder()
        .name(FieldNameToken::from_raw(&param.name))
        .parameter(param, location)
        .rust_type(TypeRef::new("String").with_option())
        .build();
      return Ok((Self::with_query_attributes(field, param), vec![]));
    };

    let is_required = location == ParameterLocation::Path || param.required.unwrap_or(false);
    let resolved = self
      .field_converter
      .resolve_with_metadata(parent_name, &param.name, schema_ref, is_required)?;

    let rust_type = if is_required {
      resolved.type_ref
    } else {
      resolved.type_ref.with_option()
    };

    let field = FieldDef::builder()
      .name(FieldNameToken::from_raw(&param.name))
      .parameter_with_schema(param, location, &resolved.schema)
      .rust_type(rust_type)
      .validation_attrs(resolved.validation_attrs)
      .build();

    Ok((Self::with_query_attributes(field, param), resolved.inline_types))
  }

  /// Applies the serialization attributes of a query parameter, and leaves fields for other
  /// locations unchanged.
  fn with_query_attributes(field: FieldDef, param: &Parameter) -> FieldDef {
    if field.parameter_location != Some(ParameterLocation::Query) {
      return field;
    }

    let explode = param
      .explode
      .unwrap_or(matches!(param.style, None | Some(ParameterStyle::Form)));
    field.with_serde_attributes(explode, param.style)
  }
}

/// Groups parameters by location into a nested struct.
#[derive(Debug, Clone)]
struct ParamGroup {
  struct_name: String,
  field_name: &'static str,
  kind: StructKind,
  fields: Vec<FieldDef>,
}

impl ParamGroup {
  /// Creates a new parameter group with the given naming configuration.
  fn new(request_name: &str, suffix: &str, field_name: &'static str, kind: StructKind) -> Self {
    Self {
      struct_name: format!("{request_name}{suffix}"),
      field_name,
      kind,
      fields: vec![],
    }
  }

  /// Converts the group into a main field and nested struct definition.
  ///
  /// Returns `None` if the group has no fields.
  fn into_structs(self) -> Option<(FieldDef, StructDef)> {
    if self.fields.is_empty() {
      return None;
    }

    let outer_attrs = if self.kind == StructKind::QueryParams && self.fields.has_serde_as() {
      vec![OuterAttr::SerdeAs]
    } else {
      vec![]
    };

    let nested = StructDef::builder()
      .name(StructToken::new(&self.struct_name))
      .fields(self.fields)
      .outer_attrs(outer_attrs)
      .kind(self.kind)
      .build();

    let main = FieldDef::nested_struct_field(self.field_name, &self.struct_name);

    Some((main, nested))
  }
}

/// Collects parameters into location-based groups during conversion.
#[derive(Debug, Clone)]
struct Collector {
  path: ParamGroup,
  query: ParamGroup,
  header: ParamGroup,
  cookie: ParamGroup,
  all: Vec<FieldDef>,
}

impl Collector {
  /// Creates a new collector with empty groups for each parameter location.
  fn new(request_name: &str) -> Self {
    Self {
      path: ParamGroup::new(
        request_name,
        PATH_PARAMS_SUFFIX,
        PATH_PARAMS_FIELD,
        StructKind::PathParams,
      ),
      query: ParamGroup::new(
        request_name,
        QUERY_PARAMS_SUFFIX,
        QUERY_PARAMS_FIELD,
        StructKind::QueryParams,
      ),
      header: ParamGroup::new(
        request_name,
        HEADER_PARAMS_SUFFIX,
        HEADER_PARAMS_FIELD,
        StructKind::HeaderParams,
      ),
      cookie: ParamGroup::new(
        request_name,
        COOKIE_PARAMS_SUFFIX,
        COOKIE_PARAMS_FIELD,
        StructKind::CookieParams,
      ),
      all: vec![],
    }
  }

  /// Returns the parent struct name for the given parameter location.
  fn parent_name(&self, location: ParameterLocation) -> &str {
    match location {
      ParameterLocation::Path => &self.path.struct_name,
      ParameterLocation::Query => &self.query.struct_name,
      ParameterLocation::Header => &self.header.struct_name,
      ParameterLocation::Cookie => &self.cookie.struct_name,
    }
  }

  /// Inserts a field into the appropriate location group.
  fn insert(&mut self, location: ParameterLocation, field: FieldDef) {
    self.all.push(field.clone());
    match location {
      ParameterLocation::Path => self.path.fields.push(field),
      ParameterLocation::Query => self.query.fields.push(field),
      ParameterLocation::Header => self.header.fields.push(field),
      ParameterLocation::Cookie => self.cookie.fields.push(field),
    }
  }

  /// Consumes the collector and produces main fields and nested structs.
  fn finish(self) -> (Vec<FieldDef>, Vec<StructDef>, Vec<FieldDef>) {
    let (main_fields, nested_structs) = [self.path, self.query, self.header, self.cookie]
      .into_iter()
      .filter_map(ParamGroup::into_structs)
      .unzip();

    (main_fields, nested_structs, self.all)
  }
}

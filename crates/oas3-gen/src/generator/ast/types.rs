use std::{
  cell::RefCell,
  collections::{BTreeSet, HashMap},
  sync::{Arc, LazyLock, OnceLock},
};

use num_format::{CustomFormat, Grouping, ToFormattedString};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{ToTokens, TokenStreamExt as _, quote};
use serde::{Deserialize, Serialize};
use serde_json::Number;

use super::{OperationResponse, ResponseHeadersRef, ResponseParam, ResponsePayload};
use crate::generator::ast::{DefaultAtom, FileHeaderNode, StructToken};

const I64_MIN_AS_F64: f64 = -9_223_372_036_854_775_808.0;
const I64_RANGE_END_AS_F64: f64 = 9_223_372_036_854_775_808.0;

static UNDERSCORE_FORMAT: LazyLock<CustomFormat> = LazyLock::new(|| {
  CustomFormat::builder()
    .grouping(Grouping::Standard)
    .separator("_")
    .build()
    .expect("formatter failed to build.")
});

pub fn format_number_with_underscores<T: ToFormattedString>(value: &T) -> String {
  value.to_formatted_string(&*UNDERSCORE_FORMAT)
}

/// Contains AST nodes related to types code generation.
#[derive(Debug, Clone, Default, PartialEq, Eq, bon::Builder)]
pub struct TypesRootNode {
  pub header: FileHeaderNode,
  #[builder(default)]
  pub uses: BTreeSet<String>,
}

/// A named element shares one decision across the field, its helpers and operation signatures.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UniqueItems {
  #[default]
  Ignore,
  Enforce,
  IfHashable(Arc<OnceLock<bool>>),
}

/// Type reference with wrapper support (Box, Option, Vec)
#[derive(Debug, Clone, Default, PartialEq, Eq, bon::Builder)]
pub struct TypeRef {
  pub base_type: RustPrimitive,
  pub boxed: bool,
  pub nullable: bool,
  pub is_array: bool,
  pub unique_items: UniqueItems,
  /// Value type when `base_type` is a `String`-keyed map built by [`TypeRef::map`]
  pub map_value: Option<Box<TypeRef>>,
  /// Map type path, such as `indexmap::IndexMap`, when `map_value` is set
  pub map_path: Option<&'static str>,
  /// The type that `base_type` renders when it wraps another, built by [`TypeRef::named`]
  pub item: Option<Box<TypeRef>>,
}

impl TypeRef {
  pub fn new(base_type: impl Into<RustPrimitive>) -> Self {
    Self {
      base_type: base_type.into(),
      ..Self::default()
    }
  }

  /// A `String`-keyed map of `map_type_path`, such as `indexmap::IndexMap`, holding `value`.
  #[must_use]
  pub fn map(map_type_path: &'static str, value: &TypeRef) -> Self {
    Self {
      map_value: Some(Box::new(value.clone())),
      map_path: Some(map_type_path),
      ..Self::new(Self::map_name(map_type_path, value))
    }
  }

  fn map_name(path: &str, value: &Self) -> String {
    format!("{path}<String, {}>", value.to_rust_type())
  }

  /// Arrays supply their own indirection, even for recursive items.
  #[must_use]
  pub fn array(mut item: Self, unique_items: UniqueItems) -> Self {
    item.boxed = false;
    Self {
      is_array: true,
      unique_items,
      ..Self::named(item)
    }
  }

  /// Preserve wrappers when an item or response body is used as one type.
  #[must_use]
  pub fn named(inner: TypeRef) -> Self {
    if !inner.nullable && !inner.is_array && inner.map_value.is_none() && !inner.boxed {
      return inner;
    }
    let named = Self::new(inner.to_rust_type());
    Self {
      item: Some(Box::new(inner)),
      ..named
    }
  }

  /// The scalar a vector or nullable value needs to hash. Maps, sets and floats cannot be hashed.
  pub fn hashable_leaf(&self) -> Option<&RustPrimitive> {
    if self.unique_items != UniqueItems::Ignore || self.map_value.is_some() || self.base_type.is_float() {
      return None;
    }
    self.item.as_deref().map_or(Some(&self.base_type), Self::hashable_leaf)
  }

  /// Whether this array uses an ordered set after resolving its named element.
  pub fn is_set(&self) -> bool {
    match &self.unique_items {
      UniqueItems::Ignore => false,
      UniqueItems::Enforce => true,
      UniqueItems::IfHashable(decision) => decision.get().copied().unwrap_or(false),
    }
  }

  /// The type of one value: this type without its `Option` and collection wrappers.
  #[must_use]
  pub fn element_type(&self) -> Self {
    Self {
      nullable: false,
      is_array: false,
      unique_items: UniqueItems::Ignore,
      ..self.clone()
    }
  }

  pub fn with_option(mut self) -> Self {
    self.nullable = true;
    self
  }

  pub fn unwrap_option(mut self) -> Self {
    self.nullable = false;
    self
  }

  pub fn with_vec(mut self) -> Self {
    self.is_array = true;
    self
  }

  pub fn with_boxed(mut self) -> Self {
    self.boxed = true;
    self
  }

  /// The name of the type that this refers to, when it isn't a primitive.
  #[must_use]
  pub fn custom_name(&self) -> Option<&DefaultAtom> {
    match &self.base_type {
      RustPrimitive::Custom(name) => Some(name),
      _ => None,
    }
  }

  pub fn is_string_like(&self) -> bool {
    matches!(self.base_type, RustPrimitive::String | RustPrimitive::StaticStr) && !self.is_array
  }

  /// Whether one value of this type implements `Display`: a single scalar primitive, or a
  /// type named in `text_types`
  #[must_use]
  pub fn is_display_scalar(&self, text_types: &BTreeSet<DefaultAtom>) -> bool {
    if self.is_array || self.nullable || self.boxed {
      return false;
    }
    match &self.base_type {
      RustPrimitive::Custom(name) => text_types.contains(name),
      RustPrimitive::String
      | RustPrimitive::StaticStr
      | RustPrimitive::Bool
      | RustPrimitive::Date
      | RustPrimitive::DateTime
      | RustPrimitive::Time
      | RustPrimitive::Uuid => true,
      primitive => primitive.is_number(),
    }
  }

  pub fn unboxed_base_type_name(&self) -> String {
    if let Some(inner) = &self.item {
      inner.to_rust_type()
    } else if let (Some(path), Some(value)) = (self.map_path, &self.map_value) {
      Self::map_name(path, value)
    } else {
      self.base_type.to_string()
    }
  }

  /// Get the full Rust type string
  pub fn to_rust_type(&self) -> String {
    let mut result = self.unboxed_base_type_name();
    if self.boxed {
      result = format!("Box<{result}>");
    }

    if self.is_array {
      result = if self.is_set() {
        format!("indexmap::IndexSet<{result}>")
      } else {
        format!("Vec<{result}>")
      };
    }

    if self.nullable {
      result = format!("Option<{result}>");
    }

    result
  }

  pub fn format_example(&self, example: &serde_json::Value) -> String {
    if matches!(example, serde_json::Value::Null) {
      return if self.nullable {
        "None".to_string()
      } else {
        String::new()
      };
    }

    if self.is_array {
      return self.format_array_example(example);
    }

    let inner_formatted = self.base_type.format_value(example);

    if self.boxed {
      return format!("Box::new({inner_formatted})");
    }

    inner_formatted
  }

  fn format_array_example(&self, example: &serde_json::Value) -> String {
    let serde_json::Value::Array(items) = example else {
      return if self.is_set() {
        "indexmap::IndexSet::new()".to_string()
      } else {
        "vec![]".to_string()
      };
    };

    if items.is_empty() {
      return if self.is_set() {
        "indexmap::IndexSet::new()".to_string()
      } else {
        "vec![]".to_string()
      };
    }

    let element_type = self.element_type();

    let formatted_items = items
      .iter()
      .map(|item| element_type.format_example(item))
      .collect::<Vec<String>>();

    if self.is_set() {
      format!("indexmap::IndexSet::from([{}])", formatted_items.join(", "))
    } else {
      format!("vec![{}]", formatted_items.join(", "))
    }
  }
}

impl From<RustPrimitive> for TypeRef {
  fn from(primitive: RustPrimitive) -> Self {
    TypeRef::new(primitive)
  }
}

impl From<&serde_json::Value> for TypeRef {
  fn from(value: &serde_json::Value) -> Self {
    match value {
      serde_json::Value::String(_) => TypeRef::new(RustPrimitive::String),
      serde_json::Value::Number(n) if n.is_i64() => TypeRef::new(RustPrimitive::I64),
      serde_json::Value::Number(_) => TypeRef::new(RustPrimitive::F64),
      serde_json::Value::Bool(_) => TypeRef::new(RustPrimitive::Bool),
      _ => TypeRef::new(RustPrimitive::Value),
    }
  }
}

/// Direction for rounding a float-encoded bound to an integer literal
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
  Ceil,
  Floor,
}

/// Rust primitive and standard library types
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub enum RustPrimitive {
  #[serde(rename = "i8")]
  I8,
  #[serde(rename = "i16")]
  I16,
  #[serde(rename = "i32")]
  I32,
  #[serde(rename = "i64")]
  I64,
  #[serde(rename = "i128")]
  I128,
  #[serde(rename = "isize")]
  Isize,
  #[serde(rename = "u8")]
  U8,
  #[serde(rename = "u16")]
  U16,
  #[serde(rename = "u32")]
  U32,
  #[serde(rename = "u64")]
  U64,
  #[serde(rename = "u128")]
  U128,
  #[serde(rename = "usize")]
  Usize,
  #[serde(rename = "f32")]
  F32,
  #[serde(rename = "f64")]
  F64,
  #[serde(rename = "bool")]
  Bool,
  #[default]
  #[serde(rename = "String")]
  #[strum(serialize = "String")]
  String,
  #[serde(rename = "&'static str")]
  #[strum(serialize = "&'static str")]
  StaticStr,
  #[serde(rename = "Vec<u8>")]
  #[strum(serialize = "Vec<u8>")]
  Bytes,
  #[serde(rename = "jiff::civil::Date")]
  #[strum(serialize = "jiff::civil::Date")]
  Date,
  #[serde(rename = "jiff::Timestamp")]
  #[strum(serialize = "jiff::Timestamp")]
  DateTime,
  #[serde(rename = "jiff::civil::Time")]
  #[strum(serialize = "jiff::civil::Time")]
  Time,
  #[serde(rename = "jiff::SignedDuration")]
  #[strum(serialize = "jiff::SignedDuration")]
  Duration,
  #[serde(rename = "uuid::Uuid")]
  #[strum(serialize = "uuid::Uuid")]
  Uuid,
  #[serde(rename = "serde_json::Value")]
  #[strum(serialize = "serde_json::Value")]
  Value,
  #[serde(rename = "()")]
  #[strum(serialize = "()")]
  Unit,
  #[strum(to_string = "{0}")]
  Custom(DefaultAtom),
}

impl RustPrimitive {
  pub fn is_float(&self) -> bool {
    matches!(self, RustPrimitive::F32 | RustPrimitive::F64)
  }

  pub fn is_number(&self) -> bool {
    self.is_integer() || self.is_float()
  }

  pub fn is_integer(&self) -> bool {
    self.is_unsigned_integer()
      || matches!(
        self,
        RustPrimitive::I8
          | RustPrimitive::I16
          | RustPrimitive::I32
          | RustPrimitive::I64
          | RustPrimitive::I128
          | RustPrimitive::Isize
      )
  }

  pub fn is_unsigned_integer(&self) -> bool {
    matches!(
      self,
      RustPrimitive::U8
        | RustPrimitive::U16
        | RustPrimitive::U32
        | RustPrimitive::U64
        | RustPrimitive::U128
        | RustPrimitive::Usize
    )
  }

  /// Returns `format`-overridden primitive, or `default` when no recognized
  /// `format` is present. Shared by the type resolver and value-enum converter
  /// so numeric `format` handling stays in one place.
  pub fn with_format_override(default: RustPrimitive, format: Option<&str>) -> RustPrimitive {
    format.and_then(RustPrimitive::from_format).unwrap_or(default)
  }

  pub fn from_format(format: &str) -> Option<Self> {
    match format {
      "int8" => Some(RustPrimitive::I8),
      "int16" => Some(RustPrimitive::I16),
      "int32" => Some(RustPrimitive::I32),
      "int64" => Some(RustPrimitive::I64),
      "uint8" => Some(RustPrimitive::U8),
      "uint16" => Some(RustPrimitive::U16),
      "uint32" => Some(RustPrimitive::U32),
      "uint64" => Some(RustPrimitive::U64),
      "float" => Some(RustPrimitive::F32),
      "double" => Some(RustPrimitive::F64),
      "date" => Some(RustPrimitive::Date),
      "date-time" => Some(RustPrimitive::DateTime),
      "time" => Some(RustPrimitive::Time),
      "duration" => Some(RustPrimitive::Duration),
      "byte" | "binary" => Some(RustPrimitive::Bytes),
      "uuid" => Some(RustPrimitive::Uuid),
      _ => None,
    }
  }

  pub fn format_value(&self, value: &serde_json::Value) -> String {
    match value {
      serde_json::Value::String(s) => self.format_string_value(s),
      serde_json::Value::Number(n) => {
        if matches!(self, RustPrimitive::String | RustPrimitive::StaticStr) {
          format!("\"{}\"", escape_string_literal(&n.to_string()))
        } else {
          self.format_number(n)
        }
      }
      serde_json::Value::Bool(b) => {
        if matches!(self, RustPrimitive::String | RustPrimitive::StaticStr) {
          format!("\"{b}\"")
        } else {
          b.to_string()
        }
      }
      serde_json::Value::Null => String::new(),
      serde_json::Value::Array(items) => {
        let formatted_items = items
          .iter()
          .map(|item| self.format_value(item))
          .collect::<Vec<String>>();
        format!("vec![{}]", formatted_items.join(", "))
      }
      serde_json::Value::Object(_) => serde_json::to_string(value).unwrap_or_else(|_| "...".to_string()),
    }
  }

  pub fn format_number(&self, num: &Number) -> String {
    if self.is_float() {
      let s = num.to_string();
      if s.contains('.') || s.contains(['e', 'E']) {
        s
      } else {
        format!("{s}.0")
      }
    } else if let Some(value) = num.as_i64() {
      render_integer(self, value)
    } else if let Some(value) = num.as_u64() {
      render_unsigned_integer(self, value)
    } else {
      num.to_string()
    }
  }

  pub fn format_range_bound(&self, num: &Number, rounding: Rounding) -> String {
    if self.is_float() {
      return self.format_number(num);
    }
    if let Some(value) = num.as_i64() {
      return render_integer(self, value);
    }
    if let Some(value) = num.as_u64() {
      return render_unsigned_integer(self, value);
    }
    if let Some(f) = num.as_f64() {
      let rounded = match rounding {
        Rounding::Ceil => f.ceil(),
        Rounding::Floor => f.floor(),
      };
      #[allow(clippy::cast_possible_truncation)]
      if (I64_MIN_AS_F64..I64_RANGE_END_AS_F64).contains(&rounded) {
        return render_integer(self, rounded as i64);
      }
    }
    num.to_string()
  }

  fn format_string_value(&self, s: &str) -> String {
    match self {
      RustPrimitive::Date | RustPrimitive::DateTime | RustPrimitive::Time | RustPrimitive::Duration => {
        format!("\"{}\".parse::<{self}>()?", escape_string_literal(s))
      }
      RustPrimitive::Uuid => format!("uuid::Uuid::parse_str(\"{}\")?", escape_string_literal(s)),
      _ => format!("\"{}\"", escape_string_literal(s)),
    }
  }
}

/// Memoized token streams for [`RustPrimitive::Custom`] type expressions.
///
/// Custom names are arbitrary type expressions (`Pet`, `HashMap<String, Value>`), so
/// they still need a `syn` parse. Interning the result keyed on the atom means each
/// distinct name is parsed once per run rather than once per occurrence.
fn custom_type_tokens(name: &DefaultAtom) -> TokenStream {
  thread_local! {
    static CACHE: RefCell<HashMap<DefaultAtom, TokenStream>> = RefCell::new(HashMap::new());
  }

  CACHE.with_borrow_mut(|cache| {
    cache
      .entry(name.clone())
      .or_insert_with(|| {
        syn::parse_str::<syn::Type>(name)
          .unwrap_or_else(|_| panic!("Failed to parse RustPrimitive: {name}"))
          .into_token_stream()
      })
      .clone()
  })
}

fn append_ident(tokens: &mut TokenStream, ident: &str) {
  tokens.append(Ident::new(ident, Span::call_site()));
}

impl ToTokens for RustPrimitive {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    match self {
      RustPrimitive::I8 => append_ident(tokens, "i8"),
      RustPrimitive::I16 => append_ident(tokens, "i16"),
      RustPrimitive::I32 => append_ident(tokens, "i32"),
      RustPrimitive::I64 => append_ident(tokens, "i64"),
      RustPrimitive::I128 => append_ident(tokens, "i128"),
      RustPrimitive::Isize => append_ident(tokens, "isize"),
      RustPrimitive::U8 => append_ident(tokens, "u8"),
      RustPrimitive::U16 => append_ident(tokens, "u16"),
      RustPrimitive::U32 => append_ident(tokens, "u32"),
      RustPrimitive::U64 => append_ident(tokens, "u64"),
      RustPrimitive::U128 => append_ident(tokens, "u128"),
      RustPrimitive::Usize => append_ident(tokens, "usize"),
      RustPrimitive::F32 => append_ident(tokens, "f32"),
      RustPrimitive::F64 => append_ident(tokens, "f64"),
      RustPrimitive::Bool => append_ident(tokens, "bool"),
      RustPrimitive::String => append_ident(tokens, "String"),
      RustPrimitive::StaticStr => tokens.extend(quote! { &'static str }),
      RustPrimitive::Bytes => tokens.extend(quote! { Vec<u8> }),
      RustPrimitive::Date => tokens.extend(quote! { jiff::civil::Date }),
      RustPrimitive::DateTime => tokens.extend(quote! { jiff::Timestamp }),
      RustPrimitive::Time => tokens.extend(quote! { jiff::civil::Time }),
      RustPrimitive::Duration => tokens.extend(quote! { jiff::SignedDuration }),
      RustPrimitive::Uuid => tokens.extend(quote! { uuid::Uuid }),
      RustPrimitive::Value => tokens.extend(quote! { serde_json::Value }),
      RustPrimitive::Unit => tokens.extend(quote! { () }),
      RustPrimitive::Custom(name) => tokens.extend(custom_type_tokens(name)),
    }
  }
}

impl ToTokens for TypeRef {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    let mut type_tokens = if let Some(item) = &self.item {
      item.to_token_stream()
    } else if self.map_value.is_some() {
      custom_type_tokens(&self.unboxed_base_type_name().into())
    } else {
      self.base_type.to_token_stream()
    };

    if self.boxed {
      type_tokens = quote! { Box<#type_tokens> };
    }

    if self.is_array {
      type_tokens = if self.is_set() {
        quote! { indexmap::IndexSet<#type_tokens> }
      } else {
        quote! { Vec<#type_tokens> }
      };
    }

    if self.nullable {
      type_tokens = quote! { Option<#type_tokens> };
    }

    type_tokens.to_tokens(tokens);
  }
}

impl ToTokens for OperationResponse {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    let response_enum = &self.name;
    let generics = generic_args(
      self
        .value
        .iter()
        .chain(self.failure.iter())
        .map(ToTokens::to_token_stream),
    );
    quote! { #response_enum #generics }.to_tokens(tokens);
  }
}

impl ToTokens for ResponseParam {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    let body = &self.body;
    match &self.headers {
      Some(ResponseHeadersRef { wrapper, name }) => quote! { #wrapper<#name, #body> }.to_tokens(tokens),
      None => body.to_tokens(tokens),
    }
  }
}

impl ToTokens for ResponsePayload {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    match self {
      Self::Value => quote! { Value }.to_tokens(tokens),
      Self::Failure => quote! { Failure }.to_tokens(tokens),
      Self::None | Self::Raw | Self::Unread => {}
    }
  }
}

/// Renders `<A, B>` for the given arguments, or nothing when there are none.
pub fn generic_args(args: impl IntoIterator<Item = TokenStream>) -> TokenStream {
  let args = args.into_iter().collect::<Vec<_>>();
  if args.is_empty() {
    quote! {}
  } else {
    quote! { <#(#args),*> }
  }
}

impl PartialEq<&str> for TypeRef {
  fn eq(&self, other: &&str) -> bool {
    self.to_rust_type() == *other
  }
}

impl PartialEq<String> for TypeRef {
  fn eq(&self, other: &String) -> bool {
    self.to_rust_type() == *other
  }
}

impl std::str::FromStr for RustPrimitive {
  type Err = std::convert::Infallible;

  fn from_str(s: &str) -> Result<Self, Self::Err> {
    Ok(match s {
      "i8" => RustPrimitive::I8,
      "i16" => RustPrimitive::I16,
      "i32" => RustPrimitive::I32,
      "i64" => RustPrimitive::I64,
      "i128" => RustPrimitive::I128,
      "isize" => RustPrimitive::Isize,
      "u8" => RustPrimitive::U8,
      "u16" => RustPrimitive::U16,
      "u32" => RustPrimitive::U32,
      "u64" => RustPrimitive::U64,
      "u128" => RustPrimitive::U128,
      "usize" => RustPrimitive::Usize,
      "f32" => RustPrimitive::F32,
      "f64" => RustPrimitive::F64,
      "bool" => RustPrimitive::Bool,
      "String" => RustPrimitive::String,
      "Vec<u8>" => RustPrimitive::Bytes,
      "jiff::civil::Date" => RustPrimitive::Date,
      "jiff::Timestamp" => RustPrimitive::DateTime,
      "jiff::civil::Time" => RustPrimitive::Time,
      "jiff::SignedDuration" => RustPrimitive::Duration,
      "uuid::Uuid" => RustPrimitive::Uuid,
      "serde_json::Value" => RustPrimitive::Value,
      "()" => RustPrimitive::Unit,
      custom => RustPrimitive::Custom(custom.into()),
    })
  }
}

impl From<&str> for RustPrimitive {
  fn from(s: &str) -> Self {
    s.parse().unwrap()
  }
}

impl From<String> for RustPrimitive {
  fn from(s: String) -> Self {
    RustPrimitive::from(s.as_str())
  }
}

impl From<StructToken> for RustPrimitive {
  fn from(token: StructToken) -> Self {
    RustPrimitive::Custom(token.to_atom())
  }
}

impl From<&StructToken> for RustPrimitive {
  fn from(token: &StructToken) -> Self {
    RustPrimitive::Custom(token.to_atom())
  }
}

impl From<&String> for RustPrimitive {
  fn from(s: &String) -> Self {
    RustPrimitive::from(s.as_str())
  }
}

fn escape_string_literal(s: &str) -> String {
  s.replace('\\', "\\\\")
    .replace('"', "\\\"")
    .replace('\n', "\\n")
    .replace('\r', "\\r")
    .replace('\t', "\\t")
}

fn render_integer(primitive: &RustPrimitive, value: i64) -> String {
  match primitive {
    RustPrimitive::I8 if value <= i64::from(i8::MIN) => "i8::MIN".to_string(),
    RustPrimitive::I8 if value >= i64::from(i8::MAX) => "i8::MAX".to_string(),
    RustPrimitive::I8 => format!("{}i8", format_number_with_underscores(&value)),
    RustPrimitive::I16 if value <= i64::from(i16::MIN) => "i16::MIN".to_string(),
    RustPrimitive::I16 if value >= i64::from(i16::MAX) => "i16::MAX".to_string(),
    RustPrimitive::I16 => format!("{}i16", format_number_with_underscores(&value)),
    RustPrimitive::I32 if value <= i64::from(i32::MIN) => "i32::MIN".to_string(),
    RustPrimitive::I32 if value >= i64::from(i32::MAX) => "i32::MAX".to_string(),
    RustPrimitive::I32 => format!("{}i32", format_number_with_underscores(&value)),
    RustPrimitive::I64 => format!("{}i64", format_number_with_underscores(&value)),
    _ => value.to_string(),
  }
}

pub fn render_unsigned_integer(primitive: &RustPrimitive, value: u64) -> String {
  match primitive {
    RustPrimitive::U8 if value >= u64::from(u8::MAX) => "u8::MAX".to_string(),
    RustPrimitive::U8 => format!("{}u8", format_number_with_underscores(&value)),
    RustPrimitive::U16 if value >= u64::from(u16::MAX) => "u16::MAX".to_string(),
    RustPrimitive::U16 => format!("{}u16", format_number_with_underscores(&value)),
    RustPrimitive::U32 if value >= u64::from(u32::MAX) => "u32::MAX".to_string(),
    RustPrimitive::U32 => format!("{}u32", format_number_with_underscores(&value)),
    RustPrimitive::U64 => format!("{}u64", format_number_with_underscores(&value)),
    _ => value.to_string(),
  }
}

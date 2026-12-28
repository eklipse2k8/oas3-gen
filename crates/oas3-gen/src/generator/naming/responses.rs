use std::collections::{BTreeSet, HashSet};

use itertools::Itertools;
use oas3::{
  Spec,
  spec::{Operation, Response},
};

use crate::{
  generator::{
    naming::{
      constants::{
        CLIENT_EVENT_STREAM_TYPE, CLIENT_SSE_FRAME_TYPE, RESPONSE_HEADERS_SEPARATOR, RESPONSE_HEADERS_SUFFIX,
        RESPONSE_UNION_FALLBACK_SUFFIX, RESPONSE_UNION_SEPARATOR, RESPONSE_UNION_STREAM_SUFFIX,
        SERVER_EVENT_STREAM_TYPE,
      },
      identifiers::{ensure_unique, to_rust_type_name},
    },
    schema_registry::SchemaRegistry,
  },
  utils::SchemaRefName,
};

const SUCCESS_RESPONSE_PREFIX: char = '2';

pub struct ResponseTypes {
  pub success: Vec<String>,
  pub error: Vec<String>,
}

pub fn extract_response_type_name(registry: &SchemaRegistry, operation: &Operation) -> Option<String> {
  find_primary_response(registry.spec(), operation)
    .and_then(|resp| extract_schema_name_from_response(&resp))
    .map(|s| registry.rust_name(&s))
}

pub fn extract_all_response_content_types(spec: &Spec, operation: &Operation) -> Vec<String> {
  find_primary_response(spec, operation)
    .map(|resp| resp.content.keys().cloned().collect())
    .unwrap_or_default()
}

pub fn extract_all_response_types(registry: &SchemaRegistry, operation: &Operation) -> ResponseTypes {
  let spec = registry.spec();
  let mut success_set = HashSet::new();
  let mut error_set = HashSet::new();

  let Some(responses) = operation.responses.as_ref() else {
    return ResponseTypes {
      success: vec![],
      error: vec![],
    };
  };

  for (code, resp_ref) in responses {
    if let Ok(resp) = resp_ref.resolve(spec)
      && let Some(schema_name) = extract_schema_name_from_response(&resp)
    {
      let rust_name = registry.rust_name(&schema_name);
      if is_success_code(code) {
        success_set.insert(rust_name);
      } else if is_error_code(code) {
        error_set.insert(rust_name);
      }
    }
  }

  ResponseTypes {
    success: success_set.into_iter().collect(),
    error: error_set.into_iter().collect(),
  }
}

fn find_primary_response(spec: &Spec, operation: &Operation) -> Option<Response> {
  let responses = operation.responses.as_ref()?;
  responses
    .iter()
    .find(|(code, _)| code.starts_with(SUCCESS_RESPONSE_PREFIX))
    .or_else(|| responses.iter().next())
    .and_then(|(_, resp_ref)| resp_ref.resolve(spec).ok())
}

pub fn is_success_code(code: &str) -> bool {
  code.starts_with(SUCCESS_RESPONSE_PREFIX)
}

pub fn is_error_code(code: &str) -> bool {
  code.starts_with('4') || code.starts_with('5')
}

pub fn extract_schema_name_from_response(response: &Response) -> Option<String> {
  response
    .content
    .values()
    .next()?
    .schema
    .as_ref()
    .and_then(SchemaRefName::schema_ref_name)
}

/// Names the union over several response body types, e.g. `BasicErrorOrValidationError`.
///
/// `members` are rendered Rust types in canonical order, each named by
/// [`union_member_name`]. A name already in use gets a `Body` suffix, then a numeric one.
pub fn union_name<'a>(members: impl IntoIterator<Item = &'a str>, taken: &BTreeSet<String>) -> String {
  let base = members
    .into_iter()
    .map(union_member_name)
    .join(RESPONSE_UNION_SEPARATOR);
  if taken.contains(&base) {
    ensure_unique(&format!("{base}{RESPONSE_UNION_FALLBACK_SUFFIX}"), taken)
  } else {
    base
  }
}

/// Names one member of a response union after its rendered type: `Pet` for `Pet`, and
/// `PetStream` for an event stream of `Pet` items.
pub fn union_member_name(member: &str) -> String {
  stream_item(member).map_or_else(
    || to_rust_type_name(member),
    |item| format!("{}{RESPONSE_UNION_STREAM_SUFFIX}", to_rust_type_name(item)),
  )
}

/// The type a client reads a `text/event-stream` of `item`s as.
pub fn client_stream_type(item: &str) -> String {
  format!("{CLIENT_EVENT_STREAM_TYPE}<{item}>")
}

/// The type a server returns a `text/event-stream` of `item`s as.
pub fn server_stream_type(item: &str) -> String {
  format!("{SERVER_EVENT_STREAM_TYPE}<'static, {item}>")
}

/// The frame a client reads each `payload` of a `text/event-stream` in, its event name a
/// `String` unless the stream declares `event`.
pub fn sse_frame_type(payload: &str, event: Option<&str>) -> String {
  match event {
    Some(event) => format!("{CLIENT_SSE_FRAME_TYPE}<{payload}, {event}>"),
    None => format!("{CLIENT_SSE_FRAME_TYPE}<{payload}>"),
  }
}

/// The item a stream type streams, outside the frame a client reads it in.
fn stream_item(member: &str) -> Option<&str> {
  let item = generic_argument(member, CLIENT_EVENT_STREAM_TYPE)
    .or_else(|| generic_argument(member, SERVER_EVENT_STREAM_TYPE)?.strip_prefix("'static, "))?;
  Some(generic_argument(item, CLIENT_SSE_FRAME_TYPE).unwrap_or(item))
}

fn generic_argument<'a>(rust_type: &'a str, generic: &str) -> Option<&'a str> {
  rust_type.strip_prefix(generic)?.strip_prefix('<')?.strip_suffix('>')
}

/// Names the struct over a set of response headers, e.g. `LinkAndLocationHeaders`.
///
/// `headers` are the original header names in declaration order. A name already in
/// use gets a numeric suffix.
pub fn headers_name<'a>(headers: impl IntoIterator<Item = &'a str>, taken: &BTreeSet<String>) -> String {
  let base = headers
    .into_iter()
    .map(to_rust_type_name)
    .join(RESPONSE_HEADERS_SEPARATOR);
  ensure_unique(&format!("{base}{RESPONSE_HEADERS_SUFFIX}"), taken)
}

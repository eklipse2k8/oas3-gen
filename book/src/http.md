# HTTP Requests and Responses

An OpenAPI operation ties an HTTP method and URL path to its parameters, authentication
requirements, request body, and possible responses. This chapter documents the shared
rules `oas3-gen` applies to both clients and servers when turning those HTTP
declarations into Rust types.

Examples come from `fixtures/petstore.json` and omit unrelated fields and attributes.
For worked application code that calls clients or implements servers with these types,
see [Client Generation](./client-generation.md) and
[Server Generation](./server-generation.md).

- [Operations and Parameters](#operations-and-parameters)
- [Security Schemes](#security-schemes)
- [Multipart Form Bodies](#multipart-form-bodies)
- [Responses](#responses)

## Operations and Parameters

Every operation under `paths` becomes a client method, a server trait method, and a
server route, named after its `operationId` converted to `snake_case`. The operation's
parameters and request body live together in a request struct named after that
operation. For example, `showPetById` becomes `show_pet_by_id()`, taking a
`ShowPetByIdRequest` whose `path` and `header` fields hold its path and header
parameters.

Operations declared under `webhooks` appear only in server output. In the petstore, the
`petAdopted` webhook generates the `pet_adopted()` trait method and the
`/webhooks/petAdopted` route, while client output omits it.

Each operation inherits its path item's parameters, including on webhooks and
callbacks. An operation can override a parameter by declaring the same name and
location. If a webhook or callback route has no segment for a path parameter,
`oas3-gen` omits that field and reports a warning with `--verbose`.

### Path Item References

OpenAPI 3.1 allows an entry under `paths` or `webhooks` to reference a reusable Path
Item under `components.pathItems` instead of listing operations inline. The petstore
defines its vaccination endpoints this way:

```json
"/pets/{petId}/vaccinations": { "$ref": "#/components/pathItems/PetVaccinations" }
```

`PetVaccinations` defines the shared `petId` parameter alongside a `get` operation
(`listVaccinations`) and a `post` operation (`recordVaccination`). `oas3-gen` resolves
the reference and emits `list_vaccinations()` and `record_vaccination()` on both the
client and the server, as if they had been written directly under `paths`. The
`inventoryLow` webhook references `InventoryLowWebhook` the same way, producing the
server's `inventory_low()` method.

Path Item components can reference other Path Item components in a chain, and fields
placed beside a `$ref` (such as a `summary`) override fields on the target component.
Only local `#/components/pathItems/` references within the same document are resolved;
a missing target or a reference cycle yields no operations for that entry.

### Query Parameters

OpenAPI's default serialization for query parameters is `style: form` with
`explode: true`. For an array, that sends one `name=value` pair per element with the
key repeated. In the petstore, `searchPets` leaves `style` and `explode` unset on its
`tags` parameter:

```json
{
  "name": "tags",
  "in": "query",
  "description": "Pets carrying any of these tags, one `tags=` pair per tag",
  "schema": { "type": "array", "items": { "type": "string" } }
}
```

The generated query struct stores the array as a [`Vec`][rustdoc-vec]:

```rust
pub struct SearchPetsRequestQuery {
    /* ... */
    /// Pets carrying any of these tags, one `tags=` pair per tag
    pub tags: Option<Vec<String>>,
    /// Pets in any of these statuses, one `statuses=` pair per status
    pub statuses: Option<Vec<PetStatus>>,
    /* ... */
}
```

Passing `["calm", "shy"]` sends `tags=calm&tags=shy`. See
[Query Arrays](./client-generation.md#query-arrays) for client serialization and
[Receiving Request Parameters](./server-generation.md#receiving-request-parameters) for
how generated servers extract repeated query keys.

When a parameter sets `explode: false`, all items travel in a single `name=value` pair,
joined by `,` (`form`), a space (`spaceDelimited`), or `|` (`pipeDelimited`).
`oas3-gen` attaches a `serde_with` adapter to join and split them. The adapter is typed by
the item, so an array of enums, integers, or strings joins each item through `Display` and
splits it through `FromStr`. In the petstore, `listPets` declares `tags` with `style: form`
and `explode: false`:

```rust
pub struct ListPetsRequestQuery {
    /* ... */
    /// Only return pets that carry every listed tag
    #[serde_as(as = "Option<oas3_gen_support::StringWithCommaSeparator<String>>")]
    pub tags: Option<Vec<String>>,
}
```

Now `"calm"` and `"shy"` travel as `tags=calm,shy`. Because there is no delimiter
escaping, a tag containing a literal comma is split into two values on the receiving
side.

### Header Parameters

Parameters declared with `in: header` are grouped into the request struct's `header`
field, and `oas3-gen` emits [`http::HeaderName`][rustdoc-http-header-name] constants
for custom headers (reusing `http::header` constants for standard HTTP headers). As
OpenAPI specifies, header parameters named `Accept`, `Content-Type`, or `Authorization`
are ignored, because media types control `Accept` and `Content-Type`, and
[Security Schemes](#security-schemes) control `Authorization`. See
[Header Emission](./generation-options.md#header-emission) for the `--all-headers`
flag and examples.

### Cookie Parameters

Parameters declared with `in: cookie` travel in the `Cookie` header and are grouped
into the request struct's `cookie` field. The petstore's `getPetCard` declares two
optional cookies, `cardTheme` and `recentlyViewed` (shown here without attributes):

```rust
pub struct GetPetCardRequest {
    pub path: GetPetCardRequestPath,
    pub cookie: GetPetCardRequestCookie,
}

pub struct GetPetCardRequestCookie {
    /// The visitor's preferred card theme
    pub card_theme: Option<GetPetCardRequestCookieCardTheme>,
    /// Pets the visitor viewed recently, most recent first
    pub recently_viewed: Option<Vec<uuid::Uuid>>,
}
```

Cookie parameters use OpenAPI's `form` style: array items are joined with commas into a
single value, and each `name=value` pair is percent-encoded using the
[`cookie`][rustdoc-cookie] crate. See
[Cookie Parameters](./client-generation.md#cookie-parameters) for client encoding and
[Receiving Cookie Parameters](./server-generation.md#receiving-cookie-parameters) for
server parsing.

Cookies that carry authentication credentials should be declared as an `apiKey`
security scheme with `in: cookie` (like the petstore's `SessionCookie`) rather than as
ordinary cookie parameters; see [Security Schemes](#security-schemes).

### Deprecated Operations

Operations marked `deprecated: true` are still generated. On clients, the generated
method carries Rust's [`#[deprecated]`][reference-deprecated] attribute (see
[Deprecated Operations](./client-generation.md#deprecated-operations)); on servers, the
trait method omits `#[deprecated]` so implementing the trait doesn't trigger warnings.
A deprecated schema property, such as `Pet.tag`, receives `#[deprecated]` on its struct
field in both client and server output.

## Security Schemes

OpenAPI separates authentication into two parts: a *security scheme* under
`components.securitySchemes` describes a credential and where it travels, and a
*security requirement* under `security` lists which schemes an operation accepts.
`oas3-gen` generates credential handling for `apiKey` schemes (in headers, query
parameters, or cookies) and `http` bearer token schemes.

Here is how the petstore declares a header API key (`ApiKeyAuth`) and applies it as the
API's default requirement:

```json
{
  "security": [{ "ApiKeyAuth": [] }],
  "components": {
    "securitySchemes": {
      "ApiKeyAuth": {
        "type": "apiKey",
        "in": "header",
        "name": "X-Api-Key",
        "description": "Key issued in the Petstore partner dashboard."
      }
    }
  }
}
```

The scheme key (`ApiKeyAuth`) drives the generated Rust field and method names, while
`name` (`X-Api-Key`) sets the HTTP header name. Operations inherit top-level `security`
unless they declare their own `security` array.

A bearer scheme is an `http` scheme whose `scheme` is `bearer` (matched
case-insensitively, following HTTP conventions). It omits `name` because bearer tokens
always travel in `Authorization: Bearer <token>`:

```json
{
  "components": {
    "securitySchemes": {
      "BearerAuth": { "type": "http", "scheme": "bearer", "bearerFormat": "JWT" }
    }
  }
}
```

A `bearerFormat` such as `"JWT"` is purely informational and doesn't affect generated
code. Header parameters named `Authorization` don't generate credentials either; see
[Header Emission](./generation-options.md#header-emission).

### Requirements

A `security` array is a list of alternatives: an incoming request only needs to satisfy
one entry, while every scheme listed *inside* a single entry is required together. The
petstore demonstrates every combination:

| Operation's `security` | Meaning | Petstore example |
|---|---|---|
| `[{"ApiKeyAuth": []}]` (inherited) | Header key required | `listApiKeys` |
| `[{"QueryKey": []}, {"SessionCookie": []}]` | Query key *or* session cookie | `createApiKey` |
| `[{"ApiKeyAuth": [], "SessionCookie": []}]` | Header key *and* session cookie | `getApiKey` |
| `[{"BearerAuth": []}, {"ApiKeyAuth": []}]` | Bearer token *or* header key | `revokeApiKey` |
| `[{}, {"ApiKeyAuth": []}]` | Anonymous access allowed, or header key | `listPets` |
| `[]` or `[{}]` | Anonymous access (overrides top-level `security`) | `getHealth` |

Here `QueryKey` is an `apiKey` in the `api_key` query parameter, `SessionCookie` is an
`apiKey` in the `session` cookie, and `BearerAuth` is the bearer scheme above.

On generated servers, a credential field is required (`SecretString`) only when *every*
alternative requires it. Otherwise it is optional (`Option<SecretString>`), and the
extractor checks that at least one alternative is satisfied. Remember that generated
extractors only verify *presence*; your service method still decides whether a key is
authorized.

Security schemes `oas3-gen` doesn't handle, such as HTTP Basic authentication, OAuth
2.0, and OpenID Connect, emit a generation warning when referenced and don't produce
credential fields. Whenever an operation includes an alternative containing an
unsupported scheme, *all* of that operation's generated credential fields become
optional because the extractor can't verify the full security expression. In the
petstore, `replaceApiKey` (`BasicAuth` or `ApiKeyAuth`) and `adoptPet` (OAuth 2.0,
OpenID Connect, or `ApiKeyAuth`) both receive `api_key_auth` as an `Option`, leaving
full enforcement to your service.

### Keeping Keys Out of Logs

Generated servers store every API key and bearer token as a
[`secrecy::SecretString`][rustdoc-secret-string], and generated clients use the same
type for query keys and bearer tokens. `SecretString` formats as `[REDACTED]` in
`Debug` output, zeroes its memory on drop, and intentionally omits
[`Display`][rustdoc-display], [`Serialize`][rustdoc-serde-serialize], and
[`PartialEq`][rustdoc-partial-eq].

Client header keys use sensitive [`http::HeaderValue`][rustdoc-http-header-value]
values, which format as `Sensitive` in `Debug` output (though their bytes aren't
zeroed on drop).

To inspect a `SecretString`, bring [`secrecy::ExposeSecret`][rustdoc-expose-secret]
into scope and call `expose_secret()` (see
[Reading and Checking Keys](./server-generation.md#reading-and-checking-keys)). Once
exposed, the returned `&str` is ordinary text, so avoid logging it.

For walkthroughs on each side, see
[Sending Credentials](./client-generation.md#sending-credentials) and
[Receiving Credentials](./server-generation.md#receiving-credentials).

## Multipart Form Bodies

An operation whose request body uses `multipart/form-data` gets a body struct in
`types.rs`. On the client, each field becomes one or more multipart parts; on the
server, the generated handler parses incoming parts back into that struct. Each part
takes the property's wire name and an encoding derived from the property's schema plus
any OpenAPI `encoding` entry.

Let's look at four properties of the petstore's `IntakeForm` (used by
`submitIntakeForm`):

```json
"IntakeForm": {
  "type": "object",
  "description": "A shelter intake form",
  "required": ["name", "attachments"],
  "properties": {
    "name": { "type": "string" },
    "file": {
      "anyOf": [{ "type": "string", "format": "binary" }, { "type": "null" }],
      "description": "The previous owner's records"
    },
    "attachments": { "type": "array", "items": { "type": "string", "format": "binary" } },
    "quality": { "$ref": "#/components/schemas/CoatQuality" }
  }
}
```

That generates `name: String`, `file: Option<Vec<u8>>`, `attachments: Vec<Vec<u8>>`,
and `quality: Option<CoatQuality>`. The full `IntakeForm` also exercises base64 text,
numbers, dates, nested objects, maps, and `encoding` overrides. For client and server
code examples, see
[Sending Multipart Bodies](./client-generation.md#sending-multipart-bodies) and
[Receiving Multipart Bodies](./server-generation.md#receiving-multipart-bodies).

### Choosing the Part for Each Property

Without an explicit `encoding` override, each property type maps to multipart parts as
follows:

| Property schema | Part produced |
|---|---|
| `type: string` with `format: binary` | File part (`application/octet-stream`) carrying raw bytes |
| Untyped schema, such as `{}` | File part carrying raw bytes (OpenAPI 3.1 treats untyped multipart properties as binary) |
| `type: string` or string `enum` | Text part holding the string |
| `type: string` with `format: byte` | Text part holding base64 text |
| `type: integer`, `number`, `boolean`, or numeric `enum` | Text part holding the formatted value, such as `3` or `true` |
| `format: date`, `date-time`, `time`, or `uuid` | Text part holding the serialized value, such as `2026-10-07T16:42:52Z` |
| `type: object`, a `$ref` to one, or a discriminated `oneOf` | `application/json` part |
| Untagged `anyOf`/`oneOf`, or a freeform schema (`additionalProperties: true`) | Text part if the value is a string; `application/json` part otherwise |
| `type: array` | One part per element, encoded by the rules above |
| `additionalProperties` | One part per map entry, named by its key |

For schemas used *only* as multipart bodies, an untyped property becomes
[`Vec<u8>`][rustdoc-vec] and `items: {}` becomes `Vec<Vec<u8>>`, allowing one field to
carry multiple uploaded files (as `uploadMedia`'s `cover` and `file` properties do). If
the same schema also appears in a JSON response or another struct, the field remains
[`serde_json::Value`][rustdoc-serde-json-value] so its JSON representation doesn't
change, and `oas3-gen` emits a warning.

Sending non-string untagged union values as `application/json` lets the server tell the
string `"5"` apart from the number `5` when reconstructing the struct.

### Encoding Objects

An entry under a media type's `encoding` map (an OpenAPI *Encoding Object*) overrides how
one property is formatted.

Setting `contentType` changes the `Content-Type` header on that property's parts, with
a few safety rules:

- If `contentType` lists multiple comma-separated types (such as
  `image/png, image/jpeg`), `oas3-gen` uses the first one and warns because a single
  part can only carry one `Content-Type`.
- A wildcard like `image/*` isn't a concrete media type, so `oas3-gen` falls back to
  the default (`application/octet-stream` for `IntakeForm.thumbnail`) and warns.
- A JSON `contentType` serializes the value as JSON, so a string with
  `contentType: application/json` is sent quoted as `"hello"`.
- Objects are always serialized as JSON. Requesting a non-JSON `contentType` like
  `application/xml` on an object keeps `application/json` and emits a warning.
- Any non-UTF-8 `charset` on a text part is rewritten to `charset=utf-8` with a
  warning, because Rust strings are UTF-8.

Setting `style`, `explode`, or `allowReserved` switches a non-file property to
query-style serialization (ignoring `contentType` for text values and skipping
percent-encoding; file properties stay file parts):

| Property kind | Encoding | Parts produced |
|---|---|---|
| Array | `explode: true` (default for `form`) | One part per element |
| Array | `explode: false` | One part with elements joined by `,` (`form`), space (`spaceDelimited`), or `\|` (`pipeDelimited`) |
| Object | `style: deepObject` | One part per member, named `property[member]` |
| Object | `style: form`, `explode: true` | One part per member, named by the member |
| Object | `style: form`, `explode: false` | One part with alternating names and values, such as `min,1,max,5` |

In the petstore, `IntakeForm` exercises these directly: `ids` uses `pipeDelimited` with
`explode: false`, `filter` uses `deepObject`, `range` uses `form` with `explode: false`,
and `extras` uses `form` with `explode: true`.

As with query parameters, delimiter-joined serialization has no escaping. An element
containing the delimiter (like `a,b` in a comma-joined list) arrives as two elements.
An unsupported `style` such as `matrix` falls back to `form` with a warning.

Encoding Objects can also declare per-part `headers`. Generated clients don't send part
headers and generated servers don't expose them, so `oas3-gen` warns whenever a part
header is marked `required: true`.

### Generation Warnings

`oas3-gen` also warns when a multipart specification relies on behavior it can't match
literally:

- An `encoding` entry names a property that doesn't exist on the body schema.
- The top-level body schema isn't an object with properties (for example, a `oneOf`);
  parts are derived from its JSON form, so binary fields aren't sent as files.
- The media type is a `multipart/*` subtype other than `multipart/form-data` (such as
  `multipart/mixed`); the client still sends `multipart/form-data`.
- A property name contains `"` or a line break, which can't appear in a part header.
- An array contains nested arrays, whose inner arrays are sent as JSON text.

Note also that the underlying OpenAPI parser doesn't retain `contentEncoding`, so a
`type: string` property with `contentEncoding: base64` travels as a plain text part
rather than `application/octet-stream`.

## Responses

All operations in a generated module share a single response enum named `ApiResponse`
in `types.rs` (renamed to `ApiResponseType` if one of your schemas already claims the
name `ApiResponse`). Its variants cover every HTTP status declared across the selected
operations, parameterized by `Value` for 2xx successes and `Failure` for all other
statuses (omitting either type parameter if no status uses it).

`ApiResponse` also includes an `Other` variant for undeclared responses, shaped
according to whether you generated a client or a server:

| Variant shape | Meaning |
|---|---|
| `Ok(Value)`, `Created(Value)`, ... | A 2xx status that carries a body or headers in at least one operation |
| `NotFound(Failure)`, `Conflict(Failure)`, ... | A non-2xx declared status that carries a body or headers |
| `NoContent`, `NotModified`, ... | A status that has neither a body nor [headers](#response-headers) in any operation |
| `ClientError(http::StatusCode, Failure)` | A status range such as `4XX`, carrying the concrete status code |
| `Unknown(http::StatusCode, Failure)` | The OpenAPI `default` response, when it carries a body |
| `Other(Box<reqwest::Response>)` | Client output: an undeclared status, or a declared status with an undeclared media type, returned unread |
| `Other(http::StatusCode, Vec<u8>)` | Server output: an undeclared status with a raw byte body, emitted when no operation uses `default` |

Status-carrying variants use [`http::StatusCode`][rustdoc-http-status]. Because
[`reqwest::Response`][rustdoc-reqwest-response] isn't [`Clone`][rustdoc-clone], a
client's `ApiResponse` derives only [`Debug`][rustdoc-debug], while a server's
`ApiResponse` derives both `Debug` and `Clone`.

Each operation supplies concrete types for the two *response classes* (`Value` for 2xx,
`Failure` for everything else). Before wrapping headers, the body types in a class pick
its type parameter as follows:

| Bodies declared in the class | Type parameter |
|---|---|
| None | [`()`][rustdoc-unit] |
| One type `T` | `T` |
| One type `T`, plus a status in that class that carries a payload slot with no body | [`Option<T>`][rustdoc-option] |
| Multiple types | An untagged payload union such as `ErrorOrProblem` |
| Multiple types, plus a status in that class that carries a payload slot with no body | `Option<Union>` |

For example, `showPetById` returns `Problem` on `404` and `Error` on `4XX` and
`default`, so its `Failure` type is `ErrorOrProblem`. Operations that share the same
set of body types reuse the same union enum.

### Response Headers

When any status in a response class declares response headers, that class wraps its
body in `WithHeaders<Headers, Body>`, emitted alongside `ApiResponse` (with a numeric
suffix if a schema already uses the name `WithHeaders`):

```rust
/// A response body together with the headers its response declares.
#[derive(Debug, Clone)]
pub struct WithHeaders<Headers, Body> {
    pub headers: Headers,
    pub body: Body,
}
```

`Headers` is a generated struct containing one field per declared header across that
class, named after its headers (such as `XNextHeaders` or `ETagAndXCacheHeaders`,
reused by operations with the same header set and suffixed on collision). Even a
bodyless status like `204` can carry headers, in which case its `WithHeaders.body` is
`()` or `Option<...>`.

A header field is optional unless *every* status in that response class marks it
required. On the client:

- A missing or unparseable optional header becomes `None`.
- For a comma-separated list header, empty items and surrounding whitespace are ignored
  (so an empty header becomes an empty list), while any invalid item turns the whole
  optional list into `None`.
- A missing or unparseable required response header causes `parse_response()` to return
  an error.

`Content-Type` entries under OpenAPI response `headers` are ignored. Headers without a
schema default to [`String`][rustdoc-string]. Enums used in response headers implement
[`FromStr`][rustdoc-from-str] in both client and server output, and custom response
headers get `http::HeaderName` constants alongside request headers.

Here is the `ApiResponse` enum and the pagination header struct for `listPets` from the
full petstore client:

```rust
/// Response enum shared by every operation.
///
/// `Value` is the operation's success body type and `Failure` its error body type.
/// A status code is a unit variant when no operation gives it a body.
#[derive(Debug)]
pub enum ApiResponse<Value, Failure> {
    ///200
    Ok(Value),
    ///201
    Created(Value),
    ///202
    Accepted(Value),
    ///204
    NoContent(Value),
    ///304
    NotModified,
    ///400
    BadRequest(Failure),
    ///401
    Unauthorized(Failure),
    ///404
    NotFound(Failure),
    ///409
    Conflict(Failure),
    ///422
    UnprocessableEntity(Failure),
    ///4XX
    ClientError(http::StatusCode, Failure),
    ///default
    Unknown(http::StatusCode, Failure),
    ///Response the operation does not declare, by status or media type; carries it unread.
    Other(Box<reqwest::Response>),
}

/// Response headers that share one status class in an operation.
#[derive(Debug, Clone, PartialEq, oas3_gen_support::Default)]
pub struct XNextAndXTotalCountAndXRequestIdHeaders {
    /// A link to the next page of results
    pub x_next: Option<String>,
    /// Number of pets that match the filters
    pub x_total_count: Option<i64>,
    /// Echo of the request's correlation identifier
    pub x_request_id: Option<uuid::Uuid>,
}
```

Notice why `NoContent` carries `Value` while `NotModified` is a unit variant: no
petstore operation sends a `204` body, but `describePets` declares an `Allow` header on
its `204` response, whereas `304` has neither a body nor headers anywhere in the spec.
Meanwhile, `listPets` returns
`ApiResponse<WithHeaders<XNextAndXTotalCountAndXRequestIdHeaders, Pets>, Error>` on
both the client and the server. See
[Reading Responses](./client-generation.md#reading-responses) and
[Returning Responses](./server-generation.md#returning-responses) for examples.

### Response Media Types

Each declared status maps its media type to a Rust body type:

| Declared media type | Rust body type |
|---|---|
| JSON, including `+json` types such as `application/problem+json` | The generated schema type |
| `text/*`, such as `text/plain` | [`String`][rustdoc-string] (or parsed via `FromStr` / formatted via `Display` for types with a text representation) |
| Binary types, such as `image/png` or `application/octet-stream` | [`Vec<u8>`][rustdoc-vec] (or `reqwest::Body` on a client with [`--raw-body`](./generation-options.md#raw-response-bodies)) |
| `text/event-stream` | An event stream; see [Server-Sent Events](#server-sent-events) |

For text responses, string and byte bodies stay untouched. Other types that have a text
representation are parsed on the client through `FromStr` (trimming leading and
trailing whitespace first) and written on the server through `Display`. Objects and
other types without a text representation are encoded and decoded as JSON.

For instance, `getPetCard` returns `ApiResponse<String, Problem>` (`text/plain` on
`200`, `application/problem+json` on `404`), while `getPetPhoto` returns
`ApiResponse<Vec<u8>, Problem>` (or `ApiResponse<reqwest::Body, Problem>` with
`--raw-body`).

When decoding a response on the client, `oas3-gen` matches the status code first: exact
status before a range like `4XX`, and ranges before `default`, regardless of the order
they appear in the specification. It then matches the response's `Content-Type`
(ignoring parameters like `charset`) using these rules:

- A status with no declared body accepts any response.
- Any JSON or XML media type matches any subtype of that same syntax (so
  `application/json` also accepts `application/problem+json`).
- Other concrete media types match themselves, and ranges like `image/*` match any of
  their subtypes.
- Wildcards also match the concrete media type a generated server emits: JSON for JSON
  values, `application/octet-stream` for raw bytes, and `text/plain` for text.
- If a status declares a binary media type for an object that requires JSON decoding
  (such as an error struct under `application/octet-stream`), the client also accepts
  JSON, provided that status doesn't already declare a JSON media type or the same body
  under a text media type.

If a status declares a body and the response arrives with a missing or unmatched
`Content-Type`, the client returns `ApiResponse::Other` instead of falling through to a
broader status range. For example, an HTML `404` page returns `Other` when `404`
expects JSON `Problem`, rather than falling back to `4XX`.

See [Reading Responses](./client-generation.md#reading-responses) and
[Returning Responses](./server-generation.md#returning-responses) for how both sides
handle media types in practice.

### Server-Sent Events

A `text/event-stream` response delivers a stream of Server-Sent Events instead of one
response body. When the response schema describes a single event payload `T` (as in
`streamPetVitals` with `VitalsReading`), the client receives
`oas3_gen_support::EventStream<oas3_gen_support::SseFrame<T>>` and the server returns
`futures::stream::BoxStream<'static, T>`.

When the schema models an entire SSE frame (an object with `data` whose properties are
drawn exclusively from `data`, `event`, `id`, and `retry`), `oas3-gen` treats it as a
frame type: the client aliases `SseFrame` with the declared `data` and `event` types,
the server converts each item into a full Axum SSE event, and the stream yields that
frame type directly. Inside a payload union, a stream member takes its item type's name
with a `Stream` suffix, such as `ContentResponseOrAssistantEventFrameStream`.

Walk through both sides in
[Reading Server-Sent Events](./client-generation.md#reading-server-sent-events) and
[Streaming Server-Sent Events](./server-generation.md#streaming-server-sent-events).

[reference-deprecated]: https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-deprecated-attribute
[rustdoc-clone]: https://doc.rust-lang.org/std/clone/trait.Clone.html
[rustdoc-cookie]: https://docs.rs/cookie/0.18.4/cookie/
[rustdoc-debug]: https://doc.rust-lang.org/std/fmt/trait.Debug.html
[rustdoc-display]: https://doc.rust-lang.org/std/fmt/trait.Display.html
[rustdoc-expose-secret]: https://docs.rs/secrecy/0.10.3/secrecy/trait.ExposeSecret.html
[rustdoc-from-str]: https://doc.rust-lang.org/std/str/trait.FromStr.html
[rustdoc-http-header-name]: https://docs.rs/http/1.6.0/http/header/struct.HeaderName.html
[rustdoc-http-header-value]: https://docs.rs/http/1.6.0/http/header/struct.HeaderValue.html
[rustdoc-http-status]: https://docs.rs/http/1.6.0/http/status/struct.StatusCode.html
[rustdoc-option]: https://doc.rust-lang.org/std/option/enum.Option.html
[rustdoc-partial-eq]: https://doc.rust-lang.org/std/cmp/trait.PartialEq.html
[rustdoc-reqwest-response]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Response.html
[rustdoc-secret-string]: https://docs.rs/secrecy/0.10.3/secrecy/type.SecretString.html
[rustdoc-serde-json-value]: https://docs.rs/serde_json/1.0.157/serde_json/enum.Value.html
[rustdoc-serde-serialize]: https://docs.rs/serde/1.0.230/serde/trait.Serialize.html
[rustdoc-string]: https://doc.rust-lang.org/std/string/struct.String.html
[rustdoc-unit]: https://doc.rust-lang.org/std/primitive.unit.html
[rustdoc-vec]: https://doc.rust-lang.org/std/vec/struct.Vec.html

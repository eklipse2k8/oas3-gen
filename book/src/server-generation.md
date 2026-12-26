# Server Generation

Server generation writes an Axum router, a service trait, and the request and response
types for your API. Your job is to implement that trait for your application state and
hand it to the generated router. In this chapter, we'll start with a single petstore
endpoint and then follow a request through credentials, parameters, request bodies,
responses, and Server-Sent Events.

The commands below run from a checkout of this repository using `fixtures/petstore.json`.
If you installed `oas3-gen`, replace `cargo run --` with `oas3-gen` and pass your own
OpenAPI document. Rust excerpts assume the generated types are in scope and focus on
the handler or service logic rather than a full `main()` function and TCP listener.

- [Generating a Server Module](#generating-a-server-module)
- [Implementing the Service Trait](#implementing-the-service-trait)
- [Connecting the Router](#connecting-the-router)
- [Receiving Credentials](#receiving-credentials)
- [Receiving Request Parameters](#receiving-request-parameters)
- [Receiving Request Bodies](#receiving-request-bodies)
- [Returning Responses](#returning-responses)
- [Streaming Server-Sent Events](#streaming-server-sent-events)
- [Choosing Operations and Names](#choosing-operations-and-names)

## Generating a Server Module

The `server-mod` mode writes the types, service trait, and Axum router into a directory.
To keep our first example small, let's generate only the petstore's `listPets`
operation:

```bash
cargo run -- generate server-mod \
  -i fixtures/petstore.json -o src/api/ \
  --only list_pets
```

The `--only` flag takes normalized `snake_case` operation IDs (`list_pets` here). Drop
`--only` when you're ready to generate every operation in the specification. The output
directory holds three files:

```text
src/api/
├── mod.rs
├── types.rs
└── server.rs
```

`mod.rs` declares `types` and `server` and re-exports their items. Add `mod api;` to
your crate root and declare the dependencies used by the generated code in your
`Cargo.toml` (see [Dependencies](./generation-options.md#dependencies)).

### Generating a Separate Crate

If you'd prefer the generated server to live in its own crate with a managed manifest,
add `--workspace` and pass a crate directory to `-o`:

```bash
cargo run -- generate server-mod \
  -i fixtures/petstore.json -o petstore-server \
  --workspace
```

That creates a library crate with `Cargo.toml` and `src/lib.rs`:

```text
petstore-server/
├── Cargo.toml
└── src/
    ├── lib.rs
    ├── types.rs
    └── server.rs
```

The generated manifest lists only the crates the server source references. Instead of a
client's `reqwest`, `reqwest_cookie_store`, and `serde_html_form`, a server crate pulls
in Axum and its extractors, plus `futures` when any operation streams Server-Sent Events:

```toml
axum = { version = "0.8.5", features = ["multipart"] }
axum-extra = { version = "0.12", features = ["cookie", "query"] }
futures = "0.3"
```

See [Dependencies](./generation-options.md#dependencies) for the complete dependency
table. Because `oas3-gen` rewrites `Cargo.toml` on every run, implement your service in
a separate crate that depends on the generated crate.
[Generating a Separate Crate](./client-generation.md#generating-a-separate-crate) in
the client chapter shows a full manifest and how to wire the crate into a Cargo
workspace.

## Implementing the Service Trait

The generated `ApiServer` trait has one method for each selected operation. For our
single-operation module, `server.rs` defines `list_pets()`:

```rust
pub trait ApiServer: Send + Sync {
    /// List pets
    ///
    /// Lists pets one page at a time. Anonymous callers may list pets; an API key is optional.
    ///
    /// * Path: `GET /pets`
    fn list_pets(
        &self,
        request: ListPetsRequest,
    ) -> impl std::future::Future<
        Output = anyhow::Result<
            ApiResponse<
                WithHeaders<XNextAndXTotalCountAndXRequestIdHeaders, Pets>,
                Error,
            >,
        >,
    > + Send;
}
```

Each trait method returns a [`Future`][rustdoc-future] whose output is
[`anyhow::Result`][rustdoc-anyhow-result] wrapping `ApiResponse`, so you can implement
it with `async fn`. Here, `listPets` declares three headers (`x-next`, `X-Total-Count`,
and `X-Request-Id`) on its `200` response, so the success payload pairs `Pets` with a
generated header struct inside `WithHeaders`.

Let's implement `ApiServer` for a `PetService` struct that returns an empty page of
pets with a total count of zero:

```rust
#[derive(Clone)]
struct PetService;

impl ApiServer for PetService {
    async fn list_pets(
        &self,
        _request: ListPetsRequest,
    ) -> anyhow::Result<
        ApiResponse<WithHeaders<XNextAndXTotalCountAndXRequestIdHeaders, Pets>, Error>,
    > {
        Ok(ApiResponse::Ok(WithHeaders {
            headers: XNextAndXTotalCountAndXRequestIdHeaders {
                x_next: None,
                x_total_count: Some(0),
                x_request_id: None,
            },
            body: vec![],
        }))
    }
}
```

Notice the two layers of `Ok`: the outer `Ok` satisfies the [`Result`][rustdoc-result],
while the inner `ApiResponse::Ok` picks HTTP status `200`. `WithHeaders` keeps the
headers and body together; [Response Headers](./http.md#response-headers) explains how
header structs are named. In a real application, you'd replace the empty
[`Vec`][rustdoc-vec] with pets queried from your database.

Your service type must implement [`Send`][rustdoc-send], [`Sync`][rustdoc-sync], and
[`Clone`][rustdoc-clone] because Axum clones the router's state for incoming requests.
When you add state such as a database pool or shared configuration, choose which fields
are cheaply cloned (or wrapped in `Arc`) versus owned per clone.

One detail to note for operations marked `deprecated: true`: unlike client methods,
generated server trait methods don't carry `#[deprecated]`, so implementing the full
trait won't trigger warnings in your server crate.

## Connecting the Router

Once you have a service implementation, pass it to the generated `router()` function to
get an [`axum::Router`][rustdoc-axum-router]:

```rust
let app = api::router(PetService);
```

Here, `api` is the module we generated earlier. For our filtered petstore, `router()`
registers the `/pets` route and attaches your service as router state (the excerpt
omits imports and the generated handler function):

```rust
pub fn router<S>(service: S) -> Router
where
    S: ApiServer + Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/pets", axum::routing::get(list_pets::<S>))
        .with_state(service)
}
```

When a `GET /pets` request arrives, the generated `list_pets` handler runs Axum
extractors to pull out credentials, query parameters, and headers, builds a
`ListPetsRequest`, calls your `PetService::list_pets()`, and turns your `ApiResponse`
back into an HTTP response. You can serve `app` directly with Axum or merge it with
other routes and middleware layers.

The remaining sections use other operations from `fixtures/petstore.json`. To follow
along with them, rerun the generation command without `--only`.

## Receiving Credentials

When an operation accepts API keys or bearer tokens, its request struct includes a
`credentials` field that Axum extracts before calling your service. See
[Security Schemes](./http.md#security-schemes) for how schemes and security
requirements work in OpenAPI.

In the petstore, top-level `security` requires a header key named `ApiKeyAuth`, while
the `/staff/keys` operations exercise the other authentication combinations. Let's
generate those six operations into their own module so we can inspect their credential
structs:

```bash
cargo run -- generate server-mod \
  -i fixtures/petstore.json -o src/staff/ \
  --only list_api_keys,create_api_key,get_api_key,revoke_api_key,replace_api_key,list_audit_events \
  --enable-builders
```

The examples in this section come from `src/staff/`. Because `listApiKeys` inherits the
top-level `ApiKeyAuth` requirement, its credentials struct holds a required
[`SecretString`][rustdoc-secret-string] (the request struct excerpt omits its derives
and attributes):

```rust
/// Credentials an operation accepts, read from the request before the operation runs.
#[derive(Debug, Clone, oas3_gen_support::Default)]
pub struct ApiKeyAuthCredentials {
    /// Key issued in the Petstore partner dashboard.
    ///
    /// `ApiKeyAuth` API key, read from the `X-Api-Key` header.
    pub api_key_auth: secrecy::SecretString,
}

pub struct ListApiKeysRequest {
    pub query: ListApiKeysRequestQuery,
    pub credentials: ApiKeyAuthCredentials,
}
```

A credential field is `SecretString` when *every* security alternative requires it, and
[`Option<SecretString>`][rustdoc-option] when at least one alternative lets callers
omit it. For instance, `createApiKey` accepts *either* a query key *or* a session
cookie, so both fields on its credentials struct are optional:

```rust
/// Credentials an operation accepts, read from the request before the operation runs.
#[derive(Debug, Clone, oas3_gen_support::Default)]
pub struct QueryKeyAndSessionCookieCredentials {
    /// `QueryKey` API key, read from the `api_key` query parameter.
    pub query_key: Option<secrecy::SecretString>,
    /// `SessionCookie` API key, read from the `session` cookie.
    pub session_cookie: Option<secrecy::SecretString>,
}
```

Even though both fields are `Option`, the extractor still insists that at least one of
them is present. For an endpoint to allow anonymous requests, the operation must
include an empty security alternative (`{}`), as `listPets` does with
`[{}, {"ApiKeyAuth": []}]`. On `listPets`, `api_key_auth` is `Option<SecretString>`,
and requests without a key still reach your method.

### Extracting Credentials

Each credentials struct implements Axum's
[`FromRequestParts`][rustdoc-axum-from-request-parts], so Axum extracts headers, query
keys, and cookies before touching the request body or calling your handler.

Each credential transport has its own parsing rules:

- Cookie keys are read from the `Cookie` header using `axum-extra`'s cookie support (in
  module output, enable the `cookie` feature on `axum-extra`). Values are
  percent-decoded, so `abc%2Bdef` arrives as `abc+def`, while invalid percent-encoded
  UTF-8 such as `abc%ff` is treated as missing.
- Bearer tokens come from the `Authorization` header. The extractor matches the
  `Bearer` prefix case-insensitively and stores only the token that follows it. Other
  schemes, such as `Basic`, don't populate a bearer token field.
- An `apiKey` scheme named `Authorization` reads the entire header value. If an
  operation accepts both a bearer scheme and such an `apiKey` scheme (as
  `listAuditEvents` does), a header of `Authorization: Bearer t1` populates
  `bearer_auth` with `t1` and `token_auth` with `Bearer t1`.

When a required key is missing, or the supplied credentials don't satisfy any declared
alternative, the extractor rejects the request immediately with a plain-text `401`
response, without reading the body or running your service. For `listApiKeys`, a
missing header produces:

```text
missing API key in the `X-Api-Key` header
```

For `revokeApiKey`, which accepts either a bearer token or the header key, sending
neither produces:

```text
missing credentials for `ApiKeyAuth` or `BearerAuth`
```

Notice that these extractor rejections are always plain text, even if the operation
declares a JSON error schema for `401`. See
[Rejections from a Generated Server](./client-generation.md#rejections-from-a-generated-server)
for how a generated client reports them.

What if an operation includes a security scheme that `oas3-gen` doesn't generate
credentials for, such as HTTP Basic authentication or OAuth 2.0? Because the extractor
can't verify the complete requirement, every generated credential field for that
operation becomes optional. For example, `replaceApiKey` accepts `BasicAuth` or
`ApiKeyAuth`, so requests without `X-Api-Key` still reach your method, and your
application must enforce the full authorization rule itself (see
[Requirements](./http.md#requirements)).

### Reading and Checking Keys

The generated extractor only checks that credentials are *present*; verifying that a
key is valid and authorized belongs in your service method. Inside `list_api_keys()`,
bring [`secrecy::ExposeSecret`][rustdoc-expose-secret] into scope to read the key:

```rust
use secrecy::ExposeSecret;

let key: &str = request.credentials.api_key_auth.expose_secret();
```

If your authorization check fails, return the operation's declared `401` response:

```rust
return Ok(ApiResponse::Unauthorized(Error {
    code: 401,
    message: "The API key is not recognized.".to_string(),
}));
```

Because this response comes from your service method rather than the extractor, the
handler serializes `Error` as JSON, and a generated client decodes it into
`ApiResponse::Unauthorized`.

Credentials structs don't derive [`PartialEq`][rustdoc-partial-eq] because
`SecretString` intentionally omits it. Call `expose_secret()` when you need to compare
keys, and remember that the returned [`&str`][rustdoc-str] is plain text rather than a
redacted secret, so keep it out of logs and error messages (see
[Keeping Keys Out of Logs](./http.md#keeping-keys-out-of-logs)).

### Shared Types and Field Names

Operations that share identical security requirements reuse the same credentials
struct, even if their alternatives appear in a different order. Names are built from
the scheme names, such as `ApiKeyAuthCredentials` or
`QueryKeyAndSessionCookieCredentials`, with a numeric suffix added when two different
combinations would produce the same name. In our `src/staff/` module, `replaceApiKey`
needs an optional `ApiKeyAuth`, so it gets `ApiKeyAuthCredentials2`.

Similarly, if an operation already has a parameter named `credentials`, the request
struct's security field receives a suffix such as `credentials_2`.

### Constructing Requests in Tests

With `--enable-builders`, server request builders accept the whole credentials struct
through a `credentials()` setter. That lets unit tests construct a `ListApiKeysRequest`
and call your service method directly without spinning up an HTTP server:

```rust
let credentials = ApiKeyAuthCredentials {
    api_key_auth: secrecy::SecretString::from("example-test-key"),
};
let request = ListApiKeysRequest::builder()
    .limit(10)
    .credentials(credentials)
    .build()?;
```

Calling `build()` assembles the query struct and runs generated field validation, but
it doesn't authorize the key or run Axum's `FromRequestParts` extractor. To test
missing-credential `401` rejections, send real HTTP requests through your `router()`.

## Receiving Request Parameters

Each operation's path, query, header, and cookie parameters arrive inside nested fields
on its request struct (`request.path`, `request.query`, `request.header`, and
`request.cookie`). The generated Axum handler extracts all of them before calling your
method:

- Path parameters are extracted with Axum's `Path` extractor.
- Query parameters are extracted with
  [`axum_extra::extract::Query`][rustdoc-axum-extra-query], which collects repeated
  keys like `tags=calm&tags=shy` into a `Vec`. With `--workspace`, the generated
  manifest enables `axum-extra`'s `query` feature; with module output, enable `query`
  in your own `Cargo.toml`.
- Header parameters are read from the request headers into `request.header`.

One important distinction from generated clients: the generated server handlers do
*not* automatically call `validate()` on incoming requests. If you want to enforce
length, range, pattern, or `multipleOf` constraints from your OpenAPI schemas, bring
[`validator::Validate`][rustdoc-validate] into scope and call `request.validate()` at
the start of your service method, then return whichever error response your API
contract specifies.

### Receiving Cookie Parameters

Operation cookie parameters arrive in `request.cookie`. The generated handler parses
them from the `Cookie` header and percent-decodes every value before calling your
service (in module output, enable the `cookie` feature on `axum-extra`).

For example, the petstore's `getPetCard` operation declares two optional cookies, so
your `get_pet_card()` method reads `request.cookie.card_theme` and
`request.cookie.recently_viewed`. A few parsing rules apply to cookie values:

- A value that isn't valid percent-encoded UTF-8, such as `abc%ff`, is treated as
  missing.
- An array cookie with no items (`name=`) becomes an empty `Vec`.
- An array of strings preserves each item's text exactly as sent. Arrays of other
  types, such as numbers or enums, ignore empty items and trim whitespace around each
  item.

If a required cookie is missing or a cookie value fails to parse into its target type,
the handler replies with status `400` and a plain-text message without calling your
service. Missing the required `conversation` cookie on `listAssistantEvents` produces
the first message below, and passing an unknown `cardTheme` produces the second:

```text
Bad request: missing required cookie `conversation`
Bad request: invalid value for cookie `cardTheme`
```

## Receiving Request Bodies

When an operation declares a request body, the generated handler decodes it into
`request.body` before calling your method. The field's Rust type follows the declared
media type:

| Declared media type | `body` field |
|---|---|
| `application/json`, or a `+json` type such as `application/merge-patch+json` | The generated body type, decoded from JSON |
| `application/x-www-form-urlencoded` | The generated body type, decoded from form data |
| `text/*`, such as `text/plain` | [`String`][rustdoc-string] |
| A binary type, such as `image/png` | [`Vec<u8>`][rustdoc-vec] |
| `multipart/form-data` | The generated body type; see [Receiving Multipart Bodies](#receiving-multipart-bodies) |

For example, `setPetNotes` accepts `text/plain`, so `SetPetNotesRequest.body` is a
`String`, while `replacePetPhoto` accepts `image/png` and gives you a `Vec<u8>`. When a
text or binary body is optional, `body` is an [`Option`][rustdoc-option] and an empty
request body arrives as `None`. An optional form body (such as `unsubscribeNewsletter`)
becomes `None` when the request carries no `Content-Type` header.

If a JSON or form body is malformed, doesn't match the expected type, or arrives with
an unexpected `Content-Type`, the handler rejects the request before your method runs,
returning status `400` with a plain-text body starting with `Bad request: ` followed by
Axum's rejection message.

### Receiving Multipart Bodies

For `multipart/form-data` operations, the generated handler uses Axum's
[`Multipart`][rustdoc-axum-multipart] extractor to read each incoming part back into
your body struct. This requires Axum 0.8.5 or later with the `multipart` feature
(declared for you under `--workspace`; add it to your own `axum` dependency for module
output). See [Multipart Form Bodies](./http.md#multipart-form-bodies) for the full
mapping between schema properties and multipart parts.

Inside each multipart handler, a generated helper reads the parts in two stages. Text
parts are converted according to
[Choosing the Part for Each Property](./http.md#choosing-the-part-for-each-property)
and assembled into a JSON object, which is then deserialized into the body struct in
one pass. Because of that, `#[serde(rename)]`, defaults, and `#[serde_as]` adapters work
the same way they do for JSON requests. Binary file parts bypass JSON altogether and have
their raw bytes assigned directly onto the struct afterward.

If a required scalar part is missing or fails to parse, the handler responds with `400`
before calling your method. Sending `three` for `submitIntakeForm`'s integer `count`
part produces:

```text
Bad request: invalid multipart part `count`: expected ident at line 1 column 2
```

Arrays behave slightly differently because an empty array sends no parts on the wire: a
missing required array becomes an empty `Vec`, an optional array becomes `None` whether
omitted or empty, and `null` array items are dropped.

When the multipart body itself is optional (as in `uploadMedia`), `request.body` is an
`Option`. A request with no `Content-Type` header gives your service `None`, while a
request with another `Content-Type` such as `application/json` receives `400` with:

```text
Bad request: the body must be `multipart/form-data`
```

Keep Axum's default 2 MB request body limit in mind when accepting file uploads. Any
upload above the limit fails while reading parts and returns `400`. To raise or disable
the limit, add [`DefaultBodyLimit`][rustdoc-axum-default-body-limit] as a layer on your
router.

## Returning Responses

Your service methods return the same `ApiResponse` shapes described in
[Responses](./http.md#responses). The generated handler translates each variant into an
HTTP status code, serialized body, and any declared headers. A [`()`][rustdoc-unit] or
`None` body sends an empty response body, while `Other(status, body)` (when generated)
sends the given status with a raw byte payload.

You return typed Rust values, and the handler chooses the wire encoding from the media
type declared for that status:

| Declared media type | How the handler sends it |
|---|---|
| `application/json` | JSON via [`axum::Json`][rustdoc-axum-json] |
| A `+json` type, such as `application/problem+json` | JSON labelled with the declared `Content-Type` |
| `text/*`, such as `text/plain` | Text labelled with the declared `Content-Type` when the body is a string, byte vector, number, boolean, value enum, or named string schema; any other body is sent as JSON (labelled with the declared text type when the status declares no JSON type) |
| A binary type, such as `image/png` or `application/octet-stream` | Raw bytes with the declared `Content-Type` and no `charset` when the body is `Vec<u8>` or a string; any other body is sent as JSON |
| `text/event-stream` | Server-Sent Events; see [Streaming Server-Sent Events](#streaming-server-sent-events) |

When a status declares a wildcard media type, the handler substitutes a concrete
`Content-Type`: `application/octet-stream` for binary wildcards like `image/*`,
`text/plain` for `text/*`, and `application/json` for `*/*`. Because Rust strings are
UTF-8, any non-UTF-8 `charset` is replaced with `utf-8`, and binary responses carry no
`charset`.

Let's see how this looks in practice. The petstore's `updatePet` operation declares
`application/json` for `200` (`Pet`) and `application/problem+json` for `404` and `422`
(`Problem`). When a pet isn't found, your `update_pet()` method returns:

```rust
return Ok(ApiResponse::NotFound(Problem {
    title: Some("Pet not found".to_string()),
    status: Some(404),
    ..Problem::default()
}));
```

The handler serializes `Problem` as JSON and attaches
`Content-Type: application/problem+json`. In the same way, returning a `String` from
`get_pet_card()` sends `text/plain`, and returning a `Vec<u8>` from `get_pet_photo()`
sends `image/png`.

You can even return a status variant that the operation didn't explicitly declare, such
as `ApiResponse::Conflict` from `update_pet()`. In that case, the handler picks the
first media type the operation declares for that payload (`application/json` for `Pet`,
`application/problem+json` for `Problem`). When a payload combines multiple types in a
union (such as `ErrorOrProblem` on `showPetById`), each variant is serialized under its
own declared media type (`Error` as `application/json`, `Problem` as
`application/problem+json`). A status that allows both JSON and `text/event-stream`
works the same way, streaming its event-stream variant as SSE.

Use an `ApiResponse` variant whenever a failure is part of your API contract, such as a
`401` or `404`. Returning `Err(...)` from your trait method tells the handler to reply
with status `500`, as does returning a response header value that can't be formatted as
a valid HTTP header.

Remember that several invalid-request cases are caught by the generated handler before
your service runs, always replying with a plain-text reason rather than your JSON error
schemas:

- Missing or malformed required request headers, unparseable JSON or form bodies, and
  invalid `multipart/form-data` bodies return `400` starting with `Bad request: `.
- Path or query values that fail to parse return `400` from Axum's extractors.
- Missing required cookies or unparseable cookie values return `400`.
- Missing required credentials return `401` from the credentials extractor.

See
[Rejections from a Generated Server](./client-generation.md#rejections-from-a-generated-server)
for how a generated client handles these plain-text rejections.

## Streaming Server-Sent Events

For operations that return `text/event-stream`, the media type of
[Server-Sent Events][mdn-sse] (SSE), your service returns a stream of events instead of
a single body. In the petstore, `streamPetVitals` streams live smart-collar readings
using this response declaration:

```json
"responses": {
  "200": {
    "description": "A stream of vitals readings",
    "content": {
      "text/event-stream": {
        "schema": { "$ref": "#/components/schemas/VitalsReading" }
      }
    }
  }
}
```

The schema describes one event, so the generated trait method returns a
[`BoxStream`][rustdoc-futures-boxstream] of `VitalsReading` values:

```rust
/// Stream live smart-collar vitals as server-sent events
///
/// * Path: `GET /pets/{petId}/vitals`
fn stream_pet_vitals(
    &self,
    request: StreamPetVitalsRequest,
) -> impl std::future::Future<
    Output = anyhow::Result<
        ApiResponse<futures::stream::BoxStream<'static, VitalsReading>, ()>,
    >,
> + Send;
```

`BoxStream` comes from the `futures` crate. Under `--workspace`, the generated manifest
declares `futures` for the server crate; add `futures` to your own service crate's
`Cargo.toml` too so you can build streams.

When you already have all the items in memory, turn an iterator into a stream with
[`stream::iter()`][rustdoc-futures-iter] and box it with
[`StreamExt::boxed()`][rustdoc-futures-boxed]. This `stream_pet_vitals()` body sends a
single reading and closes the stream:

```rust
use futures::StreamExt;

let reading = VitalsReading {
    id: "reading-1".to_string(),
    heart_rate_bpm: 92,
    ..VitalsReading::default()
};
Ok(ApiResponse::Ok(futures::stream::iter([reading]).boxed()))
```

When events arrive asynchronously over time, box any `Send + 'static`
[`Stream`][rustdoc-futures-stream]. A
[`futures::channel::mpsc`][rustdoc-futures-mpsc] receiver is a common choice:

```rust
use futures::StreamExt;

let (sender, receiver) = futures::channel::mpsc::channel(16);
tokio::spawn(forward_readings(request.path.pet_id, sender));
Ok(ApiResponse::Ok(receiver.boxed()))
```

Here, `forward_readings` represents your own async task that pushes readings into
`sender`, spawned with [`tokio::spawn`][rustdoc-tokio-spawn] so the response begins
immediately. The HTTP response stays open while `sender` is alive and ends once
`forward_readings` finishes and drops it.

In `server.rs`, the generated handler wraps your stream in Axum's
[`Sse`][rustdoc-axum-sse] response and serializes each item into the JSON `data` field
of an [`Event`][rustdoc-axum-sse-event]:

```rust
Ok(ApiResponse::Ok(body)) => (
    http::StatusCode::OK,
    axum::response::sse::Sse::new(futures::StreamExt::map(body, |item| {
        axum::response::sse::Event::default().json_data(item)
    })),
)
    .into_response(),
```

If serializing an item fails, the SSE stream ends.

### Sending Whole Frames

When a `text/event-stream` response uses a frame schema (see
[Reading Whole Frames](./client-generation.md#reading-whole-frames)), your service
yields values of that frame type, and the handler converts each item into a complete
Axum SSE event. For instance, `stream_assistant_message()` returns a stream of
`AssistantEventFrame` values inside its `AssistantEventFrameStream` union variant.

For every frame type, `oas3-gen` emits a
`TryFrom<Frame> for axum::response::sse::Event` implementation in `types.rs`. That
conversion writes `data` as JSON (or raw text when `data` is a plain `string`) and
populates `event`, `id`, and `retry` whenever those fields hold values. A union of
frame types like `AssistantTokenFrame` delegates to whichever variant it holds, using
the variant's discriminator value if the member doesn't carry its own `event` field.

Here's an excerpt from the `stream_assistant_message` handler in `server.rs`:

```rust
axum::response::sse::Sse::new(futures::StreamExt::chain(
    futures::StreamExt::map(body, axum::response::sse::Event::try_from),
    futures::stream::iter([Ok(axum::response::sse::Event::default().data("[DONE]"))]),
))
```

Because `streamAssistantMessage` sets `x-speakeasy-sse-sentinel: "[DONE]"` (and
`x-sse-sentinel` works the same way), the handler chains a final `data: [DONE]` event
right after your stream finishes. Keep SSE wire constraints in mind when constructing
frames: an `event` or `id` containing a newline, an `id` containing a NUL character, or
a `retry` that isn't a non-negative whole number of milliseconds causes `try_from` to
return an error, ending the response.

## Choosing Operations and Names

At the start of this chapter, `--only list_pets` narrowed the generated trait to a
single method. [`--only` and `--exclude`](./generation-options.md#operation-filtering)
accept comma-separated normalized `snake_case` operation IDs and control which trait
methods and routes are emitted, so `--exclude upload_pet_image` keeps every operation
except image uploads.

Callbacks follow the operation that declares them. In the petstore, `adoptPet` declares
a `statusChanged` callback, which server generation emits as the
`adopt_pet_status_changed` trait method and route:

- `--only adopt_pet` includes both `adopt_pet` and `adopt_pet_status_changed`, while
  `--exclude adopt_pet` omits both.
- Naming the callback's own normalized ID overrides that pairing:
  `--only adopt_pet_status_changed` generates only the callback, and
  `--exclude adopt_pet_status_changed` drops the callback while keeping `adopt_pet`.

To rename the service trait from its default `ApiServer`, pass
[`--api-name`](./generation-options.md#api-name-override):

```bash
cargo run -- generate server-mod \
  -i fixtures/petstore.json -o src/api/ \
  --api-name PetStoreApi
```

Both the trait definition and `router()`'s trait bound switch to `PetStoreApi`. To
rename individual trait methods and their request structs, pass
[`--fn-name`](./generation-options.md#function-name-overrides) with
`operationId=new_name`. For example, `--fn-name listPets=fetch_all_pets` produces
`fetch_all_pets()` and `FetchAllPetsRequest`.

For the full set of flags, see the [Flag Summary](./generation-options.md#flag-summary),
and see [Builder Pattern](./builders.md) for constructing request structs in tests and
application code.

[mdn-sse]: https://developer.mozilla.org/en-US/docs/Web/API/Server-sent_events
[rustdoc-anyhow-result]: https://docs.rs/anyhow/1.0.105/anyhow/type.Result.html
[rustdoc-axum-default-body-limit]: https://docs.rs/axum/0.8.9/axum/extract/struct.DefaultBodyLimit.html
[rustdoc-axum-extra-query]: https://docs.rs/axum-extra/0.12.7/axum_extra/extract/struct.Query.html
[rustdoc-axum-from-request-parts]: https://docs.rs/axum/0.8.9/axum/extract/trait.FromRequestParts.html
[rustdoc-axum-json]: https://docs.rs/axum/0.8.9/axum/struct.Json.html
[rustdoc-axum-multipart]: https://docs.rs/axum/0.8.9/axum/extract/struct.Multipart.html
[rustdoc-axum-router]: https://docs.rs/axum/0.8.9/axum/struct.Router.html
[rustdoc-axum-sse]: https://docs.rs/axum/0.8.9/axum/response/sse/struct.Sse.html
[rustdoc-axum-sse-event]: https://docs.rs/axum/0.8.9/axum/response/sse/struct.Event.html
[rustdoc-clone]: https://doc.rust-lang.org/std/clone/trait.Clone.html
[rustdoc-expose-secret]: https://docs.rs/secrecy/0.10.3/secrecy/trait.ExposeSecret.html
[rustdoc-future]: https://doc.rust-lang.org/std/future/trait.Future.html
[rustdoc-futures-boxed]: https://docs.rs/futures/0.3.34/futures/stream/trait.StreamExt.html#method.boxed
[rustdoc-futures-boxstream]: https://docs.rs/futures/0.3.34/futures/stream/type.BoxStream.html
[rustdoc-futures-iter]: https://docs.rs/futures/0.3.34/futures/stream/fn.iter.html
[rustdoc-futures-mpsc]: https://docs.rs/futures/0.3.34/futures/channel/mpsc/index.html
[rustdoc-futures-stream]: https://docs.rs/futures/0.3.34/futures/stream/trait.Stream.html
[rustdoc-option]: https://doc.rust-lang.org/std/option/enum.Option.html
[rustdoc-partial-eq]: https://doc.rust-lang.org/std/cmp/trait.PartialEq.html
[rustdoc-result]: https://doc.rust-lang.org/std/result/enum.Result.html
[rustdoc-secret-string]: https://docs.rs/secrecy/0.10.3/secrecy/type.SecretString.html
[rustdoc-send]: https://doc.rust-lang.org/std/marker/trait.Send.html
[rustdoc-str]: https://doc.rust-lang.org/std/primitive.str.html
[rustdoc-string]: https://doc.rust-lang.org/std/string/struct.String.html
[rustdoc-sync]: https://doc.rust-lang.org/std/marker/trait.Sync.html
[rustdoc-tokio-spawn]: https://docs.rs/tokio/1.55.0/tokio/task/fn.spawn.html
[rustdoc-unit]: https://doc.rust-lang.org/std/primitive.unit.html
[rustdoc-validate]: https://docs.rs/validator/0.21.0/validator/trait.Validate.html
[rustdoc-vec]: https://doc.rust-lang.org/std/vec/struct.Vec.html

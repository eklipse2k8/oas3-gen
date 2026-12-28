# Client Generation

In this chapter, we'll generate a Rust HTTP client from an OpenAPI specification and
walk through using it in an application. We'll start by choosing an output layout,
creating a client, and attaching credentials. From there, we'll build requests, send
request bodies, decode responses, stream binary downloads and Server-Sent Events, and
finish by narrowing or renaming what gets generated.

The commands below run from a checkout of this repository using the petstore fixture,
`fixtures/petstore.json`. If you installed the binary, replace `cargo run --` with
`oas3-gen` and pass the path to your own specification. Rust snippets assume you've
imported the generated types. Place snippets that use `?` inside a function returning
[`anyhow::Result`][rustdoc-anyhow-result], and place calls with `.await` inside an
`async` function.

- [Client Generation](#client-generation)
  - [Choosing the Output Layout](#choosing-the-output-layout)
    - [Generating a Separate Crate](#generating-a-separate-crate)
  - [Creating a Client](#creating-a-client)
    - [Using a Custom HTTP Client](#using-a-custom-http-client)
  - [Sending Credentials](#sending-credentials)
    - [Bearer Tokens](#bearer-tokens)
    - [Cookie Keys](#cookie-keys)
    - [Keeping Keys Out of Logs](#keeping-keys-out-of-logs)
  - [Making a Request](#making-a-request)
    - [Query Arrays](#query-arrays)
    - [Cookie Parameters](#cookie-parameters)
    - [Deprecated Operations](#deprecated-operations)
  - [Sending Request Bodies](#sending-request-bodies)
    - [Sending Multipart Bodies](#sending-multipart-bodies)
  - [Reading Responses](#reading-responses)
    - [Rejections from a Generated Server](#rejections-from-a-generated-server)
    - [Decoding a Response from Your Own Transport](#decoding-a-response-from-your-own-transport)
    - [Streaming Binary Bodies](#streaming-binary-bodies)
  - [Reading Server-Sent Events](#reading-server-sent-events)
    - [Reading Whole Frames](#reading-whole-frames)
    - [Ending and Resuming a Stream](#ending-and-resuming-a-stream)
  - [Choosing Operations and Names](#choosing-operations-and-names)

## Choosing the Output Layout

`oas3-gen` gives you three layouts for client code: a single file, a module directory
inside an existing crate, or a standalone crate with its own `Cargo.toml`.

The `client` mode writes both the client and its types into a single file:

```bash
cargo run -- generate client \
  -i fixtures/petstore.json -o client.rs \
  --enable-builders
```

Passing `--enable-builders` adds the request builders we'll use throughout this
chapter. The client struct takes its name from the specification's `info.title`,
`Petstore`, producing `PetstoreClient`. If you'd prefer a different name, pass
`--api-name`, as shown in
[Choosing Operations and Names](#choosing-operations-and-names).

For larger APIs, splitting types and client methods across separate files keeps the
generated code easier to read. Switch to `client-mod` and give `-o` a directory:

```bash
cargo run -- generate client-mod \
  -i fixtures/petstore.json -o src/api/ \
  --enable-builders
```

That creates three files:

```text
src/api/
├── mod.rs
├── types.rs
└── client.rs
```

The generated `mod.rs` declares both submodules and re-exports their items:

```rust
mod types;
mod client;
pub use types::*;
pub use client::*;
```

To use this module in your project, add `mod api;` to your crate root and add the
crates referenced by the generated code to your `Cargo.toml`.
[Dependencies](./generation-options.md#dependencies) lists which crates the generator
uses and when each one is needed.

### Generating a Separate Crate

If you'd rather isolate the generated client in its own crate with a managed
`Cargo.toml`, add `--workspace` to `client-mod` and point `-o` at the crate directory.
Let's generate the petstore client in `petstore-api`:

```bash
cargo run -- generate client-mod \
  -i fixtures/petstore.json -o petstore-api \
  --enable-builders --workspace
```

Now the directory looks like a standard Cargo library crate:

```text
petstore-api/
├── Cargo.toml
└── src/
    ├── lib.rs
    ├── types.rs
    └── client.rs
```

Here, `src/lib.rs` replaces `mod.rs` as the library root. The package name comes from
the output directory name; [Crate Name](./generation-options.md#crate-name) explains
how directory names are sanitized into Cargo package names.

The generated `Cargo.toml` declares the package metadata and only the dependencies that
the generated source actually references. Here is what the petstore client produces
(omitting the generated header comment):

```toml
[package]
name = "petstore-api"
version = "0.0.0"
edition = "2024"
rust-version = "1.89"
description = "Rust client generated from the Petstore OpenAPI document"

[dependencies]
anyhow = "1.0"
bon = { version = "3.10", features = ["implied-bounds"] }
http = "1.5"
indexmap = { version = "2.14", features = ["serde"] }
jiff = { version = "1.0", features = ["serde"] }
oas3-gen-support = "0.29"
regex = "1.13"
reqwest = { version = "0.13", default-features = false, features = ["form", "json", "multipart", "http2", "native-tls", "query", "stream"] }
reqwest_cookie_store = "0.10"
secrecy = "0.10"
serde = { version = "1.0", features = ["derive"] }
serde_html_form = { version = "0.4", default-features = false, features = ["ser", "std"] }
serde_json = { version = "1.0", features = ["preserve_order"] }
serde_with = { version = "3.25", default-features = false, features = ["base64", "macros", "std", "indexmap_2", "jiff_1"] }
uuid = { version = "1.28", features = ["serde"] }
validator = { version = "0.21", features = ["derive", "indexmap"] }
```

The description comes from `info.title` (`Petstore`), and `bon` appears because we
passed `--enable-builders`. Your own API may need fewer dependencies; see
[Dependencies](./generation-options.md#dependencies) for the full table. The crate
version defaults to `0.0.0`, which you can override with
[`--module-version`](./generation-options.md#generated-manifest).

`oas3-gen` overwrites `Cargo.toml` every time you regenerate the crate. Put your
application code and extra dependencies in a separate crate that depends on this one so
regenerating the API never clobbers your edits.

Because the generated manifest has no `[workspace]` table, you can build `petstore-api`
on its own or add it to an existing Cargo workspace:

```toml
[workspace]
members = ["crates/*", "petstore-api"]
```

Then depend on it by path from your application's `Cargo.toml`:

```toml
[dependencies]
petstore-api = { path = "../petstore-api" }
```

Leave [`--visibility public`](./generation-options.md#visibility) at its default when
other crates will depend on the generated crate. Setting visibility to `crate` or
`file` restricts the re-exports in `lib.rs`, preventing external crates from using
them.

## Creating a Client

Now that we have generated client code, let's construct a `PetstoreClient`. The struct
holds a [`reqwest::Client`][rustdoc-reqwest-client] and a base
[`reqwest::Url`][rustdoc-reqwest-url].

Calling `PetstoreClient::new()` points the client at the first entry in the
specification's `servers` list (`https://api.petstore.example/v3`). To target another
environment, such as a staging or regional endpoint, call `with_base_url()`:

```rust
let client = PetstoreClient::with_base_url("https://eu-central.api.petstore.example/v3")?;
```

`with_base_url()` returns a [`Result`][rustdoc-result] because parsing the URL or
building the underlying HTTP client can fail. Substitute the URL of the server you want
to call.

### Using a Custom HTTP Client

Often you'll want to configure timeouts, default headers, TLS settings, or proxies on
the underlying `reqwest::Client`. Build that client first and pass it to
`with_client()`:

```rust
use std::time::Duration;

let http_client = reqwest::Client::builder()
    .timeout(Duration::from_secs(30))
    .build()?;

let client = PetstoreClient::with_client("https://api.petstore.example/v3", http_client)?;
```

There's one catch if your API uses [cookie API keys](#cookie-keys). Because
`with_client()` receives a `reqwest::Client` that is already built, it can't wire the
generated client's `cookies` store into it. To customize the HTTP client and keep
cookie authentication working, construct `PetstoreClient` first, attach its `cookies`
store to your [`reqwest::ClientBuilder`][rustdoc-reqwest-client-builder], and assign
the rebuilt HTTP client to `api.client`:

```rust
use std::sync::Arc;
use std::time::Duration;

let mut api = PetstoreClient::with_base_url("https://api.petstore.example/v3")?;
api.client = reqwest::Client::builder()
    .timeout(Duration::from_secs(30))
    .cookie_provider(Arc::clone(&api.cookies))
    .build()?;
```

Sharing the store through [`Arc`][rustdoc-arc] ensures that cookies added with the
generated setters (such as `with_session_cookie()`) are sent by your custom HTTP
client.

## Sending Credentials

When operations declare `apiKey` or bearer security schemes, `oas3-gen` generates
fields and builder-style setter methods on the client struct for every supported scheme
those operations use. See [Security Schemes](./http.md#security-schemes) for how
OpenAPI declares schemes and requirements.

In the petstore specification, top-level `security` requires a header key named
`ApiKeyAuth`, so most operations accept it. Individual operations also accept a query
key (`QueryKey`), a cookie key (`SessionCookie`), a bearer token (`BearerAuth`), and an
`apiKey` scheme sent in the `Authorization` header (`TokenAuth`).

Let's read the API key from the environment and attach it to a client:

```rust
let api_key = std::env::var("API_KEY")?;
let client = PetstoreClient::new().with_api_key_auth(api_key);
```

Each field and setter name comes from the security scheme's name, so `ApiKeyAuth`
becomes `api_key_auth` and `with_api_key_auth()`. If a name would collide with another
field on the client (including `client` or `base_url`), the generator adds a numeric
suffix. Schemes `oas3-gen` doesn't generate credentials for, such as the petstore's
`BasicAuth` and `PetstoreOAuth`, don't get fields or setters.

Internally, each credential is stored inside an [`Option`][rustdoc-option]. Header keys
are stored as [`http::HeaderValue`][rustdoc-http-header-value] values marked sensitive;
if you pass an empty string or characters that aren't valid in an HTTP header, the
setter leaves the field as `None`. Query keys and bearer tokens are stored as
[`secrecy::SecretString`][rustdoc-secret-string] values.

When you call an operation, its method attaches whichever configured credentials that
operation accepts. It doesn't check up front whether you've configured every required
key. If you leave a required credential unset, the client omits it from the HTTP
request, and the server rejects the call.
[Rejections from a Generated Server](#rejections-from-a-generated-server) shows what
that looks like when talking to an `oas3-gen` server.

### Bearer Tokens

Bearer token schemes get a field and setter like header keys do. The petstore's
`BearerAuth` scheme generates `with_bearer_auth()`:

```rust
let token = std::env::var("STAFF_TOKEN")?;
let client = PetstoreClient::new().with_bearer_auth(token);
```

Pass the raw token without a leading `Bearer ` prefix. When you call an operation that
accepts the scheme (such as `revokeApiKey`), the generated method calls
[`reqwest::RequestBuilder::bearer_auth()`][rustdoc-reqwest-bearer-auth], which writes
`Authorization: Bearer <token>` and marks the header value as sensitive.

Because an HTTP request carries one `Authorization` header, an operation that accepts
multiple credentials in that header can only send one of them. When you have more than
one configured, the scheme declared last in the specification wins. For example,
`listAuditEvents` accepts `BearerAuth` or `TokenAuth`, and `TokenAuth` is declared
later, so a client with both set sends `TokenAuth`.

### Cookie Keys

Cookie API keys live in a shared
[`reqwest_cookie_store::CookieStoreMutex`][rustdoc-cookie-store] stored in the client's
`cookies` field. Both `new()` and `with_base_url()` register that store with the
underlying `reqwest::Client`. To configure the petstore's session cookie, call its
setter:

```rust
let session_key = std::env::var("SESSION_KEY")?;
let client = PetstoreClient::new().with_session_cookie(session_key);
```

This inserts a cookie named `session` scoped to your base URL. Three details affect how
cookie keys travel:

- The setter stores your key verbatim without percent-encoding, so characters such as
  `/`, `=`, `:`, and `@` reach the server unchanged. Spaces and semicolons can't appear
  in a `Cookie` header value. A generated `oas3-gen` server percent-decodes cookie
  values, so a key containing an escape sequence like `%41` arrives there as `A`.
- Reqwest automatically sends cookies from its store on every request matching the
  cookie's scope, even to operations that don't declare that security scheme, and it
  also stores `Set-Cookie` headers returned by the server.
- Clones of `PetstoreClient` share the same cookie store, so calling
  `with_session_cookie()` on a clone updates the cookies for the original client as
  well.

If you're also customizing the underlying `reqwest::Client`, see
[Using a Custom HTTP Client](#using-a-custom-http-client) to make sure the store stays
attached.

### Keeping Keys Out of Logs

Formatting a generated client with `{:?}` won't leak its stored credentials. Sensitive
`HeaderValue` fields print as `Sensitive`, [`SecretString`][rustdoc-secret-string]
fields print as `[REDACTED]`, and the `cookies` store is omitted from debug output. See
[Keeping Keys Out of Logs](./http.md#keeping-keys-out-of-logs) for how `SecretString`
behaves when you inspect a key directly.

## Making a Request

With a client ready, let's call an operation. Every operation has a dedicated request
struct that groups its path, query, header, and cookie parameters into nested structs.
With `--enable-builders` enabled, you don't need to assemble those nested structs by
hand. Let's fetch a pet by ID:

```rust
let pet_id = uuid::Uuid::parse_str("0192f0c1-7a6e-7c4e-9d2a-5b1e8f3c2a10")?;
let request = ShowPetByIdRequest::builder()
    .pet_id(pet_id)
    .x_api_version("2026-10".to_string())
    .build()?;

let response = client.show_pet_by_id(request).await?;
```

Because `petId` declares `format: uuid`, its setter accepts a
[`uuid::Uuid`][rustdoc-uuid]. We left out the optional `If-None-Match` header, so the
request omits it.

Calling `build()` runs the request's generated validation checks, and calling
`client.show_pet_by_id(request)` validates the request again before sending it. Any
validation, network, or response-decoding failure is returned through the method's
outer [`anyhow::Result`][rustdoc-anyhow-result].

If you prefer struct literals over builders, the [Builder Pattern](./builders.md)
chapter compares both styles side by side and explains which errors happen at compile
time versus runtime.

`oas3-gen` generates a method for every HTTP method OpenAPI supports, including `HEAD`,
`OPTIONS`, and `TRACE`. For example, the petstore's `describePets` operation is
`OPTIONS /pets`, and its `204` response reports the allowed methods in an `Allow`
header:

```rust
if let ApiResponse::NoContent(WithHeaders { headers, .. }) =
    client.describe_pets(DescribePetsRequest::default()).await?
{
    println!("Allowed: {}", headers.allow);
}
```

### Query Arrays

How an array query parameter appears on the wire depends on its OpenAPI `style` and
`explode` settings. The petstore's `searchPets` operation demonstrates both forms:

```json
{
  "name": "colors",
  "in": "query",
  "style": "pipeDelimited",
  "explode": false,
  "schema": { "type": "array", "items": { "type": "string" } }
},
{
  "name": "tags",
  "in": "query",
  "schema": { "type": "array", "items": { "type": "string" } }
}
```

Let's search for golden retrievers matching two tags and two coat colors:

```rust
let request = SearchPetsRequest::builder()
    .q("golden retriever".to_string())
    .tags(vec!["calm".to_string(), "shy".to_string()])
    .colors(vec!["gold".to_string(), "cream".to_string()])
    .build()?;

let response = client.search_pets(request).await?;
```

The client encodes those parameters as:

```text
q=golden+retriever&colors=gold%7Ccream&tags=calm&tags=shy
```

Look closely at the difference between `tags` and `colors`. Because `tags` doesn't set
`style` or `explode`, it uses OpenAPI's query default (`form` with `explode: true`),
sending one `tags=` pair per item. Meanwhile, `colors` sets `explode: false` with
`pipeDelimited`, so its items are joined into `gold|cream` and percent-encoded as
`gold%7Ccream`.

Query structs are serialized with [`serde_html_form`][rustdoc-serde-html-form]. Any
field set to `None` is omitted, and values must be scalars or arrays of scalars. If an
untyped query parameter (like `searchPets`'s `filter`) holds a JSON object or nested
array, the client method returns an error before sending the request.

Note also that the client always percent-encodes reserved characters such as `/`, even
when a parameter sets `allowReserved: true` (as `searchPets`'s `q` parameter does).

### Cookie Parameters

Operation cookie parameters have setters like query and header parameters. The petstore's `getPetCard` operation accepts an optional `cardTheme` enum and a
`recentlyViewed` list of pet IDs. Assuming `first_viewed` and `second_viewed` are
[`uuid::Uuid`][rustdoc-uuid] values:

```rust
let request = GetPetCardRequest::builder()
    .pet_id(pet_id)
    .card_theme(GetPetCardRequestCookieCardTheme::Dark)
    .recently_viewed(vec![first_viewed, second_viewed])
    .build()?;

let response = client.get_pet_card(request).await?;
```

That request sends both parameters in a single `Cookie` header:

```text
cardTheme=dark; recentlyViewed=0192f0c1-7a6e-7c4e-9d2a-5b1e8f3c2a11%2C0192f0c1-7a6e-7c4e-9d2a-5b1e8f3c2a12
```

Array elements are joined with commas, and each cookie value is percent-encoded using
the [`cookie`][rustdoc-cookie] crate (so the separating commas become `%2C`). Optional
cookie parameters left as `None` aren't sent.

If the client also has cookies in its store, such as a [cookie API key](#cookie-keys),
they follow the operation's parameters in the same header (`cardTheme=dark; session=...`).
When a parameter and a stored cookie share the same name, the explicit parameter takes
precedence; if you leave that parameter unset, the stored cookie is still sent.

### Deprecated Operations

An operation marked `deprecated: true` in the specification is still generated, but its
client method carries Rust's [`#[deprecated]`][rust-deprecated] attribute so calling it
triggers a compiler warning. In the petstore, `listCats` has been replaced by
`listPets`:

```rust
/// List cats
///
/// Superseded by `listPets` with `x-only: cat`.
///
/// * Path: `GET /cats`
#[deprecated]
pub async fn list_cats(
    &self,
    request: ListCatsRequest,
) -> anyhow::Result<ApiResponse<WithHeaders<XNextHeaders, Cats>, Error>> {
```

The method continues to work as normal, and the operation's description (copied into
the doc comment) usually points to its replacement. While migrating your code, you can
silence the warning on a specific caller with `#[allow(deprecated)]`.

## Sending Request Bodies

When an operation declares a request body, its request struct includes a `body` field
and a `body()` builder setter. The client serializes that body according to the media
type the operation declares and sets `Content-Type` to match:

| Declared media type | How the client sends the body |
|---|---|
| `application/json` | JSON, with `Content-Type: application/json` |
| A `+json` type, such as `application/merge-patch+json` | JSON, with the declared `Content-Type` |
| `application/x-www-form-urlencoded` | URL-encoded form fields |
| `text/*`, such as `text/plain` | UTF-8 text, with the declared `Content-Type` |
| A binary type, such as `image/png` | Raw bytes, with the declared `Content-Type` |
| A wildcard, such as `*/*` or `image/*` | Based on the body's kind: JSON as `application/json`, text as `text/plain`, bytes as `application/octet-stream` |
| `multipart/form-data` | Separate multipart parts; see [Sending Multipart Bodies](#sending-multipart-bodies) |

Because Rust strings are UTF-8, any non-UTF-8 `charset` parameter on a text or JSON
media type is rewritten to `charset=utf-8`. Binary bodies don't carry a charset, so any
`charset` parameter on them is dropped.

Take the petstore's `updatePet` operation, which accepts a JSON merge patch. This
excerpt from `client.rs` shows how `update_pet()` sets the declared `Content-Type`
before serializing the body:

```rust
let mut req_builder = self
    .client
    .patch(url)
    .header(reqwest::header::CONTENT_TYPE, "application/merge-patch+json")
    .json(&request.body);
```

Keep one limitation in mind with JSON merge patches: optional fields in `PetPatch` use
[`Option`][rustdoc-option] and are skipped when `None`, so this client can't emit an
explicit JSON `null` to clear a nullable field like `nickname`.

Primitive request bodies keep their schema validation constraints too. The petstore's
`setPetNotes` operation takes a `text/plain` body with `maxLength: 2000`, so
`SetPetNotesRequest` validates the string like any other struct field:

```rust
let request = SetPetNotesRequest::builder()
    .pet_id(pet_id)
    .body("Prefers the quiet kennel by the window.".to_string())
    .build()?;

let response = client.set_pet_notes(request).await?;
```

If the string is longer than 2,000 characters, `build()` returns a validation error
immediately, and `set_pet_notes()` checks the same constraint before sending.

### Sending Multipart Bodies

Operations that accept `multipart/form-data` still take a generated body struct, and
the client method turns each property into one or more multipart parts.
[Multipart Form Bodies](./http.md#multipart-form-bodies) gives the full table of how
every schema type and OpenAPI `encoding` entry maps to parts.

Here's what the generated `submit_intake_form()` method does for four fields of the
petstore's `IntakeForm` (`name`, `file`, `attachments`, and `quality`), trimmed from
`client.rs`:

```rust
let body = request.body;
let mut form = reqwest::multipart::Form::new().percent_encode_noop();
form = form.text("name", body.name);
if let Some(value) = body.file {
    form = form
        .part(
            "file",
            reqwest::multipart::Part::bytes(value)
                .file_name("file")
                .mime_str("application/octet-stream")?,
        );
}
for value in body.attachments {
    form = form
        .part(
            "attachments",
            reqwest::multipart::Part::bytes(value)
                .file_name("attachments")
                .mime_str("application/octet-stream")?,
        );
}
if let Some(value) = body.quality {
    form = form.text("quality", value.to_string());
}
req_builder = req_builder.multipart(form);
```

Notice a few helpful details in how this [`reqwest::multipart::Form`][rustdoc-reqwest-form]
is assembled:

- Binary fields become file parts with a filename (using the property name, since
  OpenAPI doesn't carry an uploaded filename). Servers like FastAPI use the presence of
  a filename to distinguish uploaded files from text fields.
- Array fields send one part per element under the same part name, and `None` fields
  are skipped.
- The bytes are moved into each `Part` rather than copied.
- `.percent_encode_noop()` sends part names as raw UTF-8, matching browser behavior, so
  the form's `résumé` property keeps its original name.

When the entire multipart body is optional (as in `uploadMedia`), `request.body` is an
[`Option`][rustdoc-option]. Passing `None` sends a request with no body and no
`Content-Type` header. Passing `Some(...)` with every field left unset still sends an
empty `multipart/form-data` body.

## Reading Responses

Every client method returns `anyhow::Result<ApiResponse<Value, Failure>>`. The outer
`Result` reports problems before you have a valid response: validation failures,
network errors, or a body that fails to decode according to the specification. Inside
`Ok(...)`, `ApiResponse` represents the HTTP status the server actually sent, including
declared error statuses like `404`.

Let's look at the `response` we got from `client.show_pet_by_id(request).await?` in
[Making a Request](#making-a-request). That operation returns both a `Pet` and response
headers on `200`, `304` with no body, a `Problem` on `404`, and an `Error` on `4XX` or
`default`. Because the failure class uses two schemas, `oas3-gen` combines them into a
payload union named `ErrorOrProblem`:

```rust
match response {
    ApiResponse::Ok(WithHeaders { headers, body: pet }) => {
        println!("Pet: {}", pet.name);
        println!("Cache status: {:?}", headers.x_cache);
    }
    ApiResponse::NotModified => println!("Pet unchanged"),
    ApiResponse::NotFound(ErrorOrProblem::Problem(problem)) => {
        eprintln!("Not found: {:?}", problem.detail);
    }
    ApiResponse::ClientError(status, ErrorOrProblem::Error(error))
    | ApiResponse::Unknown(status, ErrorOrProblem::Error(error)) => {
        eprintln!("{status}: {}", error.message);
    }
    other => anyhow::bail!("unexpected response: {other:?}"),
}
```

Here's what each arm handles:

- `Ok` unpacks `WithHeaders` into the response `headers` and the decoded `Pet`.
- `NotModified` is a unit variant because `304` has neither a body nor declared headers.
- `ClientError` covers the `4XX` range and `Unknown` covers `default`; both carry the
  exact `http::StatusCode` returned by the server alongside the decoded payload.
- The wildcard arm catches the remaining `ApiResponse` variants because all operations
  share one response enum, including status variants that `show_pet_by_id()` won't
  produce.

Each status decodes its body according to its declared media type. For instance,
`get_pet_card()` returns `ApiResponse<String, Problem>` for its `text/plain` body, and
`get_pet_photo()` returns `ApiResponse<Vec<u8>, Problem>` for its `image/png` photo.
See [Response Media Types](./http.md#response-media-types) for the full matching rules,
or [Streaming Binary Bodies](#streaming-binary-bodies) below if you want to stream
large binary responses instead of buffering them in memory.

What happens when the server replies with something the specification didn't promise,
such as an undeclared status like `405 Method Not Allowed`, or a declared `404`
carrying an HTML proxy page instead of the declared JSON `Problem`? Rather than failing with a decode
error, the client returns `ApiResponse::Other` wrapping the unread
[`reqwest::Response`][rustdoc-reqwest-response]. That way you can still inspect the
status, headers, and raw body yourself:

```rust
if let ApiResponse::Other(response) = response {
    let status = response.status();
    let body = response.text().await?;
    eprintln!("{status}: {body}");
}
```

Response headers follow a similar pattern. An optional response header becomes `None`
when it's missing or fails to parse (and in a list header, one invalid item makes the
whole header `None`). A missing or unparseable required header makes decoding return an
error. See [Responses](./http.md#responses) for the complete rules on response classes,
payload unions, and header structs.

When decoding JSON responses, note two schema-level behaviors covered in
[Schemas and Types](./schema-types.md): structs that carry defaults also read `null` in
their required fields as defaults on client types (see
[Missing and Null Fields](./schema-types.md#missing-and-null-fields)), and `const`
properties act as defaults without rejecting other values the server sends (see
[Constant Properties](./schema-types.md#constant-properties)).

### Rejections from a Generated Server

If your client talks to a server generated by `oas3-gen`, keep one interaction in mind.
The generated server rejects missing credentials with `401` and malformed headers,
cookies, or bodies with `400` before your service code runs, sending a `text/plain`
explanation rather than the operation's JSON error schema (see
[Returning Responses](./server-generation.md#returning-responses)).

Because the client only decodes a body when its `Content-Type` matches what the status
declares, those early rejections arrive as `ApiResponse::Other` unless that status
declares `text/plain` or no body. For example, calling `list_api_keys()` without
configuring `ApiKeyAuth` gets a plain-text `401` from a generated server. Even though
`listApiKeys` declares a JSON `Error` for `401`, the client returns `ApiResponse::Other`
whose body names the missing credential. Once your client sets the required key, any
`401` returned by the service itself (for an unrecognized key, say) uses the declared
JSON body and decodes into `ApiResponse::Unauthorized` as expected.

### Decoding a Response from Your Own Transport

If you send HTTP requests through your own `reqwest` pipeline, you can still reuse the
generated response decoder. Every client request struct exposes a `parse_response()`
associated function that takes a [`reqwest::Response`][rustdoc-reqwest-response]:

```rust
let response = ShowPetByIdRequest::parse_response(http_response).await?;
```

`parse_response()` parses any declared response headers, decodes the body according to
the operation's rules, and returns the exact same `ApiResponse` type as the generated
client method.

### Streaming Binary Bodies

By default, the client buffers every binary response body into a
[`Vec<u8>`][rustdoc-vec] before returning. When an API serves large files or downloads
you'd rather stream directly to disk, pass `--raw-body` during generation:

```bash
cargo run -- generate client-mod \
  -i fixtures/petstore.json -o src/api/ \
  --enable-builders --raw-body
```

With `--raw-body`, the client leaves binary response bodies unread and hands you a
[`reqwest::Body`][rustdoc-reqwest-body] instead. This affects every response body that
would otherwise decode into `Vec<u8>`: binary media types like `image/png`, plus text
media types whose schema declares `format: binary`. JSON, text, event-stream responses,
and request bodies aren't changed.

Here's how `get_pet_photo()`'s return type changes:

```rust
pub async fn get_pet_photo(
    &self,
    request: GetPetPhotoRequest,
) -> anyhow::Result<ApiResponse<reqwest::Body, Problem>> {
    /* ... */
}
```

Because `reqwest::Body` implements [`http_body::Body`][rustdoc-http-body], you can
check `size_hint().exact()` for a known `Content-Length` and wrap the body in
[`BodyDataStream`][rustdoc-http-body-util-body-data-stream] to read it chunk by chunk.
The following example writes a pet photo straight to disk (add `futures`, `http-body`,
`http-body-util`, and `tokio` to your application's `Cargo.toml`):

```rust
use futures::StreamExt as _;
use http_body::Body as _;
use tokio::io::AsyncWriteExt as _;

if let ApiResponse::Ok(body) = response {
    println!("Photo size: {:?}", body.size_hint().exact());
    let mut file = tokio::fs::File::create("photo.png").await?;
    let mut chunks = http_body_util::BodyDataStream::new(body);
    while let Some(chunk) = chunks.next().await {
        file.write_all(&chunk?).await?;
    }
}
```

For chunked responses where the total length isn't known ahead of time,
`size_hint().exact()` returns `None`. `BodyDataStream` discards HTTP trailers (headers
sent after the body); if you need trailers too, use
[`BodyStream`][rustdoc-http-body-util-body-stream] instead.

One side effect to note: because `reqwest::Body` does not implement `Clone`, any
payload union that contains a raw body (such as `PetOrReqwestBody`) derives `Debug` but
not `Clone`.

## Reading Server-Sent Events

Some endpoints stream updates over a single HTTP connection instead of returning one
body. OpenAPI models this with a `text/event-stream` response, the media type of
[Server-Sent Events][mdn-sse] (SSE), where the schema describes a single event.

In the petstore, `streamPetVitals` streams `VitalsReading` events, so the generated
method returns:

```text
ApiResponse<oas3_gen_support::EventStream<oas3_gen_support::SseFrame<VitalsReading>>, ()>
```

`EventStream` implements [`futures::Stream`][rustdoc-futures-stream], yielding
`Result<SseFrame<VitalsReading>, DiagnosticsError>` as events arrive. Each read-only
`SseFrame` gives you access to the fields of one event:

- `data()` returns the decoded JSON payload (or call `into_data()` to take ownership of
  it when you don't need the rest of the frame).
- `event()` returns the event name, if one was sent.
- `id()` returns the last event ID set by the stream.
- `retry()` returns the latest reconnection delay requested by the stream.

Let's open the stream and print each heart-rate reading as it arrives. Because
[`StreamExt::next()`][rustdoc-futures-stream-ext] comes from the `futures` crate (which
isn't in the generated client's own dependencies), add `futures` to your application's
`Cargo.toml`:

```rust
use futures::StreamExt;

let request = StreamPetVitalsRequest::builder().pet_id(pet_id).build()?;

let mut readings = match client.stream_pet_vitals(request).await? {
    ApiResponse::Ok(readings) => readings,
    other => anyhow::bail!("unexpected response: {other:?}"),
};

while let Some(reading) = readings.next().await {
    match reading {
        Ok(frame) => println!("{} bpm", frame.data().heart_rate_bpm),
        Err(e) => eprintln!("skipped an event: {e}"),
    }
}
```

`stream_pet_vitals()` returns as soon as the response headers arrive, without waiting
for the whole stream to finish. Each event is decoded on the fly, and the loop ends
when the server closes the connection.

If a single event's payload fails to deserialize into `VitalsReading`, the stream
yields `Err(DiagnosticsError::DeserializationError { .. })` whose `path` pinpoints the
failing field (such as `data.heartRateBpm`) and then keeps reading subsequent events.
Events with no `data:` line are skipped. If reading the underlying HTTP response fails,
the stream yields `DiagnosticsError::BodyReadError` and stops.

The SSE parser follows the [HTML standard's event-stream rules][whatwg-sse]: LF, CR, and
CRLF line endings all work, comment lines and unknown fields are ignored, a leading
UTF-8 BOM is stripped, invalid UTF-8 becomes U+FFFD, and a truncated event without its
closing blank line is discarded.

### Reading Whole Frames

Sometimes an API's schema models the whole SSE frame (event name, ID, retry delay, and
data) rather than the data payload alone. Speakeasy uses this pattern, and OpenAPI 3.2
adopts it for event streams. When a `text/event-stream` object schema has `data` and
draws all its properties from `data`, `event`, `id`, and `retry`, `oas3-gen` recognizes
it as a *frame type*.

The petstore's `streamAssistantMessage` uses a frame type named `AssistantEventFrame`
(trimmed here to three event names):

```json
"AssistantEventFrame": {
  "type": "object",
  "required": ["data", "event"],
  "properties": {
    "data": { "$ref": "#/components/schemas/AssistantEvent" },
    "event": { "type": "string", "enum": ["message_start", "message_stop", "ping"] },
    "id": { "type": "string" },
    "retry": { "type": "integer", "minimum": 0 }
  }
}
```

For this schema, the client emits a type alias for `SseFrame` parameterized by the
declared `data` and `event` types:

```rust
pub type AssistantEventFrame = oas3_gen_support::SseFrame<Box<AssistantEvent>, AssistantEventFrameEvent>;
```

Each part of the frame decodes according to its schema:

- `data` follows its own schema: a plain `string` stays raw text, a string with
  `contentMediaType: application/json` and a `contentSchema` decodes into that schema,
  and any other schema (like `AssistantEvent`) decodes from JSON.
- `event` decodes into its declared type (`AssistantEventFrameEvent` here). An
  unrecognized event name yields a `DeserializationError` with `path: event`. When an
  SSE frame omits `event:`, its default name is `message` (or `None` if `event` is
  optional in the schema). Plain strings and `const` events use the default `String`
  event type.
- `id()` and `retry()` reflect the stream's running state regardless of the types
  declared on those properties. As browsers report it, a frame without an `id:` line
  keeps the stream's last ID (even if that ID arrived on a data-less frame), and
  `retry()` works the same way.

You'll also see APIs that describe an event stream as a `oneOf` of frame types, where
each branch pins `event` to a different constant. The petstore's
`streamAssistantTokens` streams `AssistantTokenFrame`, a `oneOf` of `TokenFrame`
(`event: "token"`) and `UsageFrame` (`event: "usage"`). On the client, that becomes an
enum of the aliased frames (`SseFrame<String>` and `SseFrame<Usage>`), dispatched by
the incoming `event:` name:

```rust
use futures::StreamExt;

let mut frames = match client.stream_assistant_tokens(StreamAssistantTokensRequest {}).await? {
    ApiResponse::Ok(frames) => frames,
    other => anyhow::bail!("unexpected response: {other:?}"),
};

while let Some(frame) = frames.next().await {
    match frame? {
        AssistantTokenFrame::Token(token) => print!("{}", token.data()),
        AssistantTokenFrame::Usage(usage) => println!("\n{} tokens", usage.data().output_tokens),
    }
}
```

When several frame types list the same event name, the client tries their decoders
in variant order. The first successful decoder supplies the item. If they all fail,
the stream yields the last decoder's error.

If a frame arrives with an `event:` name that none of the variants declare, the stream
yields a `DeserializationError` with `path: event` and continues to the next frame. A
frame without an `event:` line routes to the variant whose constant is `message`, if
one exists.

Two structural notes apply when frame types are reused across an API:

- If a frame schema is also used in a regular JSON body or another schema's property,
  the client keeps the generated struct for JSON uses while still reading
  `SseFrame<..>` values from the stream. If another schema references a *union* of
  frame types, that union falls back to ordinary JSON event data instead of whole-frame
  decoding.
- When a single status code can return either JSON or an event stream, as
  `streamAssistantMessage` does with `ContentResponse` and `AssistantEventFrame`, the
  client generates a payload union (`ContentResponseOrAssistantEventFrameStream`) and
  picks the variant from the response's `Content-Type`. Stream variants are named after
  their item type with a `Stream` suffix.

### Ending and Resuming a Stream

Some streaming APIs signal the end of a stream with a sentinel payload such as `[DONE]`
before closing the HTTP connection. An operation can declare that marker on its
`text/event-stream` media type using `x-sse-sentinel` or `x-speakeasy-sse-sentinel` (if
both are present, `x-sse-sentinel` takes precedence).

In the petstore, `streamAssistantMessage` declares `x-speakeasy-sse-sentinel: "[DONE]"`
and `streamAssistantTokens` declares `x-sse-sentinel: "[END]"`. When an event's data
matches the sentinel, the stream immediately ends (yielding `None`) without trying to
deserialize the sentinel itself. Without a sentinel extension, the stream runs until
the server closes it.

If a connection drops mid-stream and you want to reconnect, check `EventStream::retry()`
for the server's requested wait time and send `EventStream::last_event_id()` back (for
example, in a `Last-Event-ID` header). Both methods reflect the stream's latest state,
including updates from frames that carried no data, while each previously yielded
`SseFrame` keeps the `id()` and `retry()` values it had when it arrived.

## Choosing Operations and Names

Large OpenAPI documents often contain dozens or hundreds of endpoints when your
application only calls a handful. Use
[`--only`](./generation-options.md#operation-filtering) to generate only the methods
you need. Pass comma-separated, normalized `snake_case` operation IDs, so `listPets` and
`createPet` become `list_pets` and `create_pet`:

```bash
cargo run -- generate client-mod \
  -i fixtures/petstore.json -o src/api/ \
  --only list_pets,create_pet
```

The generated client includes only `list_pets()` and `create_pet()`, along with every
schema those two operations transitively depend on (see
[Schema Dependency Resolution](./generation-options.md#schema-dependency-resolution)).
To keep everything *except* a few operations, use `--exclude` instead: for example,
`--exclude upload_pet_image` omits `upload_pet_image()` and keeps the rest.

To rename the client struct itself instead of using the document's `info.title`, pass
[`--api-name`](./generation-options.md#api-name-override):

```bash
cargo run -- generate client-mod \
  -i fixtures/petstore.json -o src/api/ \
  --api-name PetStoreClient
```

Changing the client struct's name leaves its method names alone. To rename individual
methods, pass [`--fn-name`](./generation-options.md#function-name-overrides) with
`operationId=new_name`, repeating the flag as needed:

```bash
cargo run -- generate client-mod \
  -i fixtures/petstore.json -o src/api/ \
  --fn-name listPets=fetch_all_pets \
  --fn-name showPetById=get_pet
```

Each override updates both the client method and its request struct together:

| Operation ID | Method Name | Request Type |
|---|---|---|
| `listPets` | `fetch_all_pets` | `FetchAllPetsRequest` |
| `showPetById` | `get_pet` | `GetPetRequest` |

You then call the client using the new names, such as `client.get_pet(request)`. For
all remaining flags (visibility, enum handling, custom Serde adapters, and collection
choices), see the [Flag Summary](./generation-options.md#flag-summary).

[mdn-sse]: https://developer.mozilla.org/en-US/docs/Web/API/Server-sent_events
[rust-deprecated]: https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-deprecated-attribute
[rustdoc-anyhow-result]: https://docs.rs/anyhow/1.0.105/anyhow/type.Result.html
[rustdoc-arc]: https://doc.rust-lang.org/std/sync/struct.Arc.html
[rustdoc-cookie]: https://docs.rs/cookie/0.18.4/cookie/
[rustdoc-cookie-store]: https://docs.rs/reqwest_cookie_store/0.10.0/reqwest_cookie_store/struct.CookieStoreMutex.html
[rustdoc-futures-stream]: https://docs.rs/futures/0.3.34/futures/stream/trait.Stream.html
[rustdoc-futures-stream-ext]: https://docs.rs/futures/0.3.34/futures/stream/trait.StreamExt.html#method.next
[rustdoc-http-body]: https://docs.rs/http-body/1.1.0/http_body/trait.Body.html
[rustdoc-http-body-util-body-data-stream]: https://docs.rs/http-body-util/0.1.5/http_body_util/struct.BodyDataStream.html
[rustdoc-http-body-util-body-stream]: https://docs.rs/http-body-util/0.1.5/http_body_util/struct.BodyStream.html
[rustdoc-http-header-value]: https://docs.rs/http/1.6.0/http/header/struct.HeaderValue.html
[rustdoc-option]: https://doc.rust-lang.org/std/option/enum.Option.html
[rustdoc-reqwest-bearer-auth]: https://docs.rs/reqwest/0.13.5/reqwest/struct.RequestBuilder.html#method.bearer_auth
[rustdoc-reqwest-body]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Body.html
[rustdoc-reqwest-client]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Client.html
[rustdoc-reqwest-client-builder]: https://docs.rs/reqwest/0.13.5/reqwest/struct.ClientBuilder.html
[rustdoc-reqwest-form]: https://docs.rs/reqwest/0.13.5/reqwest/multipart/struct.Form.html
[rustdoc-reqwest-response]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Response.html
[rustdoc-reqwest-url]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Url.html
[rustdoc-result]: https://doc.rust-lang.org/std/result/enum.Result.html
[rustdoc-secret-string]: https://docs.rs/secrecy/0.10.3/secrecy/type.SecretString.html
[rustdoc-serde-html-form]: https://docs.rs/serde_html_form/0.4.2/serde_html_form/
[rustdoc-uuid]: https://docs.rs/uuid/1.30.0/uuid/struct.Uuid.html
[rustdoc-vec]: https://doc.rust-lang.org/std/vec/struct.Vec.html
[whatwg-sse]: https://html.spec.whatwg.org/multipage/server-sent-events.html#event-stream-interpretation

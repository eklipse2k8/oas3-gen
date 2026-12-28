# Generation Options

This chapter covers the command-line options that control how `oas3-gen` lays out
generated files, which operations and schemas it includes, how it names generated
items, and which optional features it enables. Each section explains when you'd use an
option and links to the walkthrough where you can see it in action. For a quick lookup
of every flag and its default, jump to the [Flag Summary](#flag-summary).

The commands below run from a checkout of this repository. If you installed `oas3-gen`,
replace `cargo run --` with `oas3-gen` and pass your own document in place of
`spec.json` or `petstore.json`. Unless noted otherwise, examples come from
`fixtures/petstore.json`, and Rust excerpts omit imports and unrelated definitions.

- [Generation Modes](#generation-modes)
- [Workspace Crate Output](#workspace-crate-output)
- [Visibility](#visibility)
- [Operation Filtering](#operation-filtering)
- [Schema Filtering](#schema-filtering)
- [API Name Override](#api-name-override)
- [Function Name Overrides](#function-name-overrides)
- [Header Emission](#header-emission)
- [Builder Generation](#builder-generation)
- [Raw Response Bodies](#raw-response-bodies)
- [Documentation Formatting](#documentation-formatting)
- [Flag Summary](#flag-summary)
- [Known Limitations](#known-limitations)

## Generation Modes

The positional `mode` argument chooses what kind of code `oas3-gen` produces. Pick
`types` when you only want data models, `client` or `client-mod` when you're calling an
API, and `server-mod` when you're implementing one:

```text
cargo run -- generate <MODE> -i spec.json -o <OUTPUT>
```

| Mode | Output | Walkthrough / Reference |
|---|---|---|
| `types` (default) | Type definitions in one file | [Schemas and Types](./schema-types.md) |
| `client` | Types and a `reqwest` client in one file | [Choosing the Output Layout](./client-generation.md#choosing-the-output-layout) |
| `client-mod` | `types.rs`, `client.rs`, and `mod.rs` in a directory | [Client Generation](./client-generation.md) |
| `server-mod` | `types.rs`, `server.rs`, and `mod.rs` in a directory | [Server Generation](./server-generation.md) |

In every mode, each type's Serde and validation derives follow how the API actually
uses that type. For a client, the petstore's `Pet` only appears in responses, so it
derives [`Deserialize`][rustdoc-serde-deserialize] without
[`Serialize`][rustdoc-serde-serialize]; `NewPet` only appears in requests, so it
derives `Serialize` and [`Validate`][rustdoc-validate] instead. Server output reverses
those directions because the server deserializes incoming requests and serializes
outgoing responses.

## Workspace Crate Output

Add `--workspace` when you want the generated code to be its own Cargo library crate,
complete with a `Cargo.toml` and `src/lib.rs`, rather than a module inside an existing
crate. You can compile that crate standalone or add it to a Cargo workspace.

```text
-w, --workspace
```

`--workspace` works with `client-mod` and `server-mod`. Passing it with `types` or
`client` produces a generation error because single-file output has no directory layout
for a crate.

Inside the generated crate, `src/lib.rs` replaces `mod.rs` as the library root while
`types.rs` and `client.rs` (or `server.rs`) contain the same code as module output. See
[Generating a Separate Crate](./client-generation.md#generating-a-separate-crate) for a
client walkthrough or
[the server version](./server-generation.md#generating-a-separate-crate) for a server.

### Crate Name

`oas3-gen` derives the Cargo package name from the final directory component of `-o`,
transliterating it to ASCII and converting it to kebab-case:

- `-o petstore-api` becomes `name = "petstore-api"` (library target `petstore_api`).
- `-o "output/Pet Store"` becomes `pet-store`.
- `-o café-api` becomes `cafe-api`.
- `-o petstore_v2` becomes `petstore-v2` (Cargo maps dashes to underscores for the
  library target, so you still import `petstore_v2`).

Generation fails if the final directory component can't form a valid Cargo package
name, for example when it becomes empty after sanitization or starts with a digit.

### Generated Manifest

The generated `Cargo.toml` contains a `[package]` table (whose `description` comes from
the document's `info.title`) and a `[dependencies]` table covering every crate the
generated source references. `oas3-gen` rewrites `Cargo.toml` on every run with a
generated-file header banner, so keep any handwritten code and extra dependencies in a
separate crate that depends on this one.

By default, the crate's version is `0.0.0`. Pass `--module-version` to set a different
version:

```bash
cargo run -- generate client-mod -i petstore.json -o petstore-api --workspace --module-version 1.0.0
```

`--module-version` requires `--workspace` because only workspace mode writes a
`Cargo.toml`.

### Dependencies

Each release of `oas3-gen` embeds the dependency versions it writes to generated
manifests (using the generator's own version for `oas3-gen-support`); it doesn't inspect
your local workspace to choose them. When you include module output inside an existing
crate instead of using `--workspace`, add the same dependencies to that crate's
`Cargo.toml`.

Only crates actually referenced by the generated source appear in the manifest. For
instance, `jiff` is added only when your schemas use `date`, `date-time`, `time`, or
`duration` formats. The table below explains what triggers each dependency:

| Crate | Added when the generated code |
|---|---|
| `anyhow` | Returns [`anyhow::Result`][rustdoc-anyhow-result] from client or server methods |
| `axum` | Builds a `server-mod` router and extractors (with the `multipart` feature) |
| `axum-extra` | Reads query parameters or cookies on the server (with `cookie` and `query`) |
| `bon` | Derives builders via `--enable-builders` |
| `futures` | Streams `text/event-stream` responses on the server using [`BoxStream`][rustdoc-futures-boxstream] |
| `http` | Emits header constants, status codes, or [`HeaderMap`][rustdoc-http-header-map] conversions |
| `indexmap` | Emits [`IndexMap`][rustdoc-indexmap-map] or [`IndexSet`][rustdoc-indexmap-set] collections |
| `jiff` | Maps `date`, `date-time`, `time`, or `duration` formats |
| `oas3-gen-support` | Uses runtime derives, diagnostics, `multipleOf` checks, comma-separated query adapters, or client event streams |
| `regex` | Emits compiled regular expressions for `pattern` validation |
| `reqwest` | Performs `client-mod` HTTP calls (including `form`, `json`, `multipart`, `http2`, `native-tls`, `query`, and `stream`) |
| `reqwest_cookie_store` | Sends cookie API keys or encodes cookie parameters on the client |
| `secrecy` | Stores API keys and bearer tokens |
| `serde` | Derives [`Serialize`][rustdoc-serde-serialize] or [`Deserialize`][rustdoc-serde-deserialize] |
| `serde_html_form` | Serializes query parameters on the client (`ser` and `std` features only) |
| `serde_json` | Uses freeform [`serde_json::Value`][rustdoc-serde-json-value] or JSON helpers |
| `serde_with` | Applies `serde_as` adapters (adds `indexmap_2` when `indexmap` is used and `jiff_1` when `jiff` is used) |
| `uuid` | Maps `format: uuid` |
| `validator` | Derives [`Validate`][rustdoc-validate] |

Two features depend on your collection policy. Under the default ordered collection
policy, `serde_json` enables `preserve_order` so freeform JSON objects keep their key
order; passing [`--no-ordered-collections`](./schema-types.md#ordering-and-collections)
omits that feature. Likewise, `validator` enables its `indexmap` feature whenever the
generated code references `indexmap`, allowing length checks like `maxItems` on
`IndexSet` and `IndexMap` fields (such as `NewPet.tags`).

## Visibility

Use `--visibility` to control how broadly generated items are exported. Leave the
default `public` when other crates will import the generated API, or tighten it to
`crate` when the generated code is internal to a single crate:

```text
-C, --visibility <LEVEL>
```

| Value | Modifier | When to use it |
|---|---|---|
| `public` (default) | `pub` | Library crates and workspace output shared across crates |
| `crate` | `pub(crate)` | Internal API modules used anywhere inside one crate |
| `file` | `pub(super)` | Items kept private to the generated module itself |

The chosen modifier applies to generated structs, enums, fields, and methods, including
[enum helper methods](./enum-types.md#helper-methods). With `--visibility crate`, for
example, `Pet` and every one of its fields are `pub(crate)`.

In module output, `file` (`pub(super)`) lets `client.rs` or `server.rs` reach the types
in `types.rs`, while `mod.rs` or `lib.rs` emits no re-exports. Always keep `--visibility
public` when generating a [workspace crate](#workspace-crate-output) that other crates
depend on. Restricting visibility to `crate` or `file` prevents callers in other crates
from reaching the re-exported items in `lib.rs`.

## Operation Filtering

When an OpenAPI specification defines many endpoints and your application only needs a
subset, use `--only` to select specific operations or `--exclude` to drop specific ones.
You can pass one of these flags per invocation, not both together:

```text
--only <id1,id2,...>
--exclude <id1,id2,...>
```

Both flags accept comma-separated normalized `snake_case` operation IDs, the same IDs
printed by `oas3-gen list operations -i spec.json`. Filtering happens before any
[`--fn-name`](#function-name-overrides) overrides take effect. In the petstore,
`--only list_pets,create_pet` keeps `listPets` and `createPet`, while
`--exclude upload_pet_image` keeps every operation except `uploadPetImage`.

Filtered-out operations are omitted from client methods as well as from server trait
methods and routes. On servers, callbacks follow the operation that declares them unless
you name the callback's own ID explicitly. See
[Choosing Operations and Names](./client-generation.md#choosing-operations-and-names)
for a client example and
[the server version](./server-generation.md#choosing-operations-and-names) for callback
filtering.

### Schema Dependency Resolution

Operation filtering trims unused types along with unused methods. `oas3-gen` gathers
the schemas referenced by your selected operations' parameters, request bodies,
response bodies, and response headers, then walks their references transitively. An
operation's parameters include the ones its path item declares for every operation on
that path. Selecting only `list_pets` pulls in `Pets` and `Pet`, plus `Species`,
`PetStatus`, and every other schema `Pet` depends on, while leaving unrelated schemas
out.

Using a base schema as a type includes every subtype its discriminator maps to.
Inheriting from that base with `allOf` alone leaves sibling types out.

## Schema Filtering

By default, `oas3-gen` emits only schemas reachable from the selected operations. If
your specification also defines shared models in `components.schemas` that no operation
references yet, pass `--all-schemas` to generate all of them:

```text
--all-schemas
```

For example, if a specification defines `Pet`, `Category`, `Store`, and `Inventory`,
and its operations only use `Pet` and `Category`, the default run emits `Pet` and
`Category` (passing `--verbose` reports how many orphaned schemas were skipped). Adding
`--all-schemas` emits all four.

You can't combine `--all-schemas` with `--only` or `--exclude` in the same command. If
you want both every schema in the document and a trimmed client, run two commands:

```bash
cargo run -- generate types -i spec.json -o types.rs --all-schemas
cargo run -- generate client -i spec.json -o client.rs --only list_pets
```

The first file holds all schemas, and the second holds the filtered client together
with the types its methods need (each output is self-contained; the client doesn't
import from `types.rs`).

## API Name Override

Use `--api-name` to override the generated client struct name (in `client` and
`client-mod` modes) or the generated service trait name (in `server-mod` mode). The
supplied name is normalized to `PascalCase`:

```text
--api-name <NAME>
```

Without `--api-name`, client names come from the document's `info.title` (`"Petstore"`
becomes `PetstoreClient`, and an empty title falls back to `ApiClient`), while server
traits default to `ApiServer`. Renaming the client or trait leaves method names
unchanged; use [`--fn-name`](#function-name-overrides) to rename methods. See the
[client](./client-generation.md#choosing-operations-and-names) and
[server](./server-generation.md#choosing-operations-and-names) chapters for examples.

## Function Name Overrides

Use `--fn-name` when an OpenAPI `operationId` produces an awkward method name and you
want to choose your own. You can match an operation by its raw `operationId` or by the
normalized ID from `oas3-gen list operations`, and repeat the flag for multiple
operations:

```text
--fn-name <ID=NAME>
```

Your chosen name is converted to `snake_case` for the method and `PascalCase` for its
request struct. Passing `--fn-name listPets=fetch_all_pets` produces `fetch_all_pets()`
and `FetchAllPetsRequest`. See
[Choosing Operations and Names](./client-generation.md#choosing-operations-and-names)
for how that looks in client and server code.

## Header Emission

`oas3-gen` emits [`http::HeaderName`][rustdoc-http-header-name] constants for custom
headers so generated code (and your own code) can reference them without repeating string
literals. By default, only request headers and
[response headers](./http.md#response-headers) used by the selected operations get
constants. Pass `--all-headers` to also emit constants for unreferenced header
parameters defined under `components.parameters`:

```text
--all-headers
```

In the petstore, `showPetById` uses `x-api-version`, so `X_API_VERSION` is always
emitted. The document also defines an unused `x-debug-trace` header in
`components.parameters`; adding `--all-headers` generates a constant for it as well:

```rust
pub const X_DEBUG_TRACE: http::HeaderName = http::HeaderName::from_static(
    "x-debug-trace",
);
```

Two rules keep header output tidy:

- Standard headers that already exist in [`http::header`][rustdoc-http-header-constants]
  (such as `Content-Type`, `Location`, and `Authorization`) never get duplicate
  constants; generated code uses `http::header::LOCATION` and its siblings directly.
- Following the OpenAPI specification, header parameters named `Accept`, `Content-Type`,
  or `Authorization` are ignored and left out of request structs, because media types
  govern `Accept` and `Content-Type` while [security schemes](./http.md#security-schemes)
  govern `Authorization`. For example, even though `listAuditEvents` declares a
  required `Authorization` header parameter, its request struct has no header field. Its
  credentials come from its security schemes instead.

## Builder Generation

Pass `--enable-builders` to add [`bon::Builder`][rustdoc-bon-builder] derives to schema
structs and validating `#[builder]` constructors to request structs:

```text
--enable-builders
```

Builders are off by default so you don't pay for the `bon` procedural macro dependency
unless you want them. Read [Builder Pattern](./builders.md) to see
[what changes in the generated code](./builders.md#what-changes-in-the-generated-code),
how to [add `bon` to your project](./builders.md#adding-bon-to-your-project), and how
schema and request builders differ.

## Raw Response Bodies

By default, a generated client reads every binary response body into a
[`Vec<u8>`][rustdoc-vec] before returning. Pass `--raw-body` to receive binary bodies
unread as a [`reqwest::Body`][rustdoc-reqwest-body] so you can stream large downloads
chunk by chunk:

```text
--raw-body
```

With `--raw-body`, `get_pet_photo()` returns `ApiResponse<reqwest::Body, Problem>`
instead of `ApiResponse<Vec<u8>, Problem>`. This flag affects only client binary
response bodies; request bodies and `server-mod` output don't change. See
[Streaming Binary Bodies](./client-generation.md#streaming-binary-bodies) for which
media types it covers and a complete streaming example.

## Documentation Formatting

Summaries and descriptions in your OpenAPI specification become `///` doc comments in
the generated Rust files. Pass `--doc-format` to pipe comments longer than 100 bytes
through the external [mdformat](https://github.com/executablebooks/mdformat) formatter
with a 100-character wrap width:

```text
--doc-format
```

Make sure `mdformat` is installed on your `PATH` before using this flag:

```bash
pip install mdformat
```

Without `--doc-format`, escaped newlines become line breaks, but long single-line
descriptions remain unwrapped. With `--doc-format`, long descriptions like the
petstore's `CollarTelemetry` comment are wrapped across lines:

```rust
/// A batch of smart-collar readings, written with JSON Schema 2020-12 keywords. Keywords without a Rust
/// equivalent are accepted and ignored.
pub struct CollarTelemetry {
    /* ... */
}
```

## Flag Summary

This table collects every code-generation option covered across the book, grouped by
what it controls. Run `oas3-gen generate --help` for input/output paths (`-i`, `-o`)
and terminal formatting options (`--color`, `--theme`, `-v`, `-q`).

| Flag | Default | Purpose | Details |
|---|---|---|---|
| `mode` | `types` | Output mode: `types`, `client`, `client-mod`, or `server-mod` | [Generation Modes](#generation-modes) |
| `-w, --workspace` | `false` | Emit a standalone/workspace crate with `Cargo.toml` and `src/` (`client-mod` or `server-mod` only) | [Workspace Crate Output](#workspace-crate-output) |
| `--module-version` | `0.0.0` | Package version in the generated `Cargo.toml` (requires `--workspace`) | [Generated Manifest](#generated-manifest) |
| `-C, --visibility` | `public` | Item visibility: `public`, `crate`, or `file` | [Visibility](#visibility) |
| `--only` | *(none)* | Generate only the listed comma-separated operation IDs | [Operation Filtering](#operation-filtering) |
| `--exclude` | *(none)* | Omit the listed comma-separated operation IDs | [Operation Filtering](#operation-filtering) |
| `--all-schemas` | `false` | Generate unreferenced component schemas too | [Schema Filtering](#schema-filtering) |
| `--api-name` | *(none)* | Custom name for the client struct or server trait | [API Name Override](#api-name-override) |
| `--fn-name` | *(none)* | Rename an operation method and request struct (`ID=NAME`); repeatable | [Function Name Overrides](#function-name-overrides) |
| `--all-headers` | `false` | Emit header constants for unused component-level header parameters | [Header Emission](#header-emission) |
| `--enable-builders` | `false` | Add `bon` builders to schema and request structs | [Builder Generation](#builder-generation) |
| `--raw-body` | `false` | Return client binary responses as unread `reqwest::Body` instead of `Vec<u8>` | [Raw Response Bodies](#raw-response-bodies) |
| `--doc-format` | `false` | Wrap long generated doc comments with `mdformat` | [Documentation Formatting](#documentation-formatting) |
| `--no-ordered-collections` | `false` | Use [`HashMap`][rustdoc-hashmap] and [`Vec`][rustdoc-vec] instead of `indexmap` collections | [Ordering and Collections](./schema-types.md#ordering-and-collections) |
| `--odata-support` | `false` | Make `@odata.*` properties optional on eligible structs | [OData Support](./schema-types.md#odata-support) |
| `-c, --customize` | *(none)* | Attach a custom `serde_with` adapter (`TYPE=PATH`); repeatable | [Type Customization](./schema-types.md#type-customization) |
| `--enum-mode` | `merge` | Enum duplicate and case handling: `merge`, `preserve`, or `relaxed` | [Enum Mode](./enum-types.md#enum-mode) |
| `--enum-layout` | `spec` | Enum variant ordering: `spec` or `sorted` | [Enum Layout](./enum-types.md#enum-layout) |
| `--no-helpers` | `false` | Omit enum variant constructor helpers | [Helper Methods](./enum-types.md#helper-methods) |

## Known Limitations

Some OpenAPI and JSON Schema rules aren't fully represented or enforced in the
generated code. Each item below notes the petstore example where it applies:

- Under `--no-ordered-collections`, an array with `uniqueItems: true` (like `Pet.tags`)
  becomes a plain `Vec` and accepts repeated elements. See
  [Ordering and Collections](./schema-types.md#ordering-and-collections).
- A property that is both optional and nullable becomes `Option<T>`, so missing fields
  and explicit `null` both deserialize to `None`, and `None` is omitted when
  serializing. Clients therefore can't send JSON `null` to clear a field in a JSON
  merge patch (such as `PetPatch.nickname` on `updatePet`), and an untyped field like
  `CollarTelemetry.anyValue` also decodes `null` as `None`.
- The generator ignores `allowReserved` on query parameters, so the client still
  percent-encodes reserved characters like `/` (for example, in `searchPets`'s `q`
  parameter).
- Query parameter values must be scalars or arrays of scalars. Putting a JSON object or
  nested array inside an untyped query parameter (like `searchPets`'s `filter`) causes
  the client method to return an error before sending the request.
- An `anyOf` whose branches require different fields isn't enforced during
  deserialization. `PetCarrier` requires either `wheels` or `straps`, yet both become
  optional fields, so an object with neither still decodes.
- Multipart part names can't include `"`, `\`, carriage returns, line feeds, or other
  control characters. The generator warns when a name contains quotes or line breaks;
  see [Generation Warnings](./http.md#generation-warnings).
- A `multipleOf` constraint that can't be checked as an integer or `u32` ratio appears
  only in the field's doc comment. See [Multiples](./schema-types.md#multiples).

[rustdoc-anyhow-result]: https://docs.rs/anyhow/1.0.105/anyhow/type.Result.html
[rustdoc-bon-builder]: https://docs.rs/bon/3.11.0/bon/derive.Builder.html
[rustdoc-futures-boxstream]: https://docs.rs/futures/0.3.34/futures/stream/type.BoxStream.html
[rustdoc-hashmap]: https://doc.rust-lang.org/std/collections/struct.HashMap.html
[rustdoc-http-header-constants]: https://docs.rs/http/1.6.0/http/header/index.html#constants
[rustdoc-http-header-map]: https://docs.rs/http/1.6.0/http/header/struct.HeaderMap.html
[rustdoc-http-header-name]: https://docs.rs/http/1.6.0/http/header/struct.HeaderName.html
[rustdoc-indexmap-map]: https://docs.rs/indexmap/2.15.0/indexmap/map/struct.IndexMap.html
[rustdoc-indexmap-set]: https://docs.rs/indexmap/2.15.0/indexmap/set/struct.IndexSet.html
[rustdoc-reqwest-body]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Body.html
[rustdoc-serde-deserialize]: https://docs.rs/serde/1.0.230/serde/trait.Deserialize.html
[rustdoc-serde-json-value]: https://docs.rs/serde_json/1.0.157/serde_json/enum.Value.html
[rustdoc-serde-serialize]: https://docs.rs/serde/1.0.230/serde/trait.Serialize.html
[rustdoc-validate]: https://docs.rs/validator/0.21.0/validator/trait.Validate.html
[rustdoc-vec]: https://doc.rust-lang.org/std/vec/struct.Vec.html

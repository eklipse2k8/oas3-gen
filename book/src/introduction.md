# oas3-gen

Welcome to the `oas3-gen` book! `oas3-gen` reads an OpenAPI 3.1 specification and writes
the Rust code for the API it describes. Depending on what your project needs, you can
generate plain data types, an asynchronous HTTP client built on
[`reqwest::Client`][rustdoc-reqwest-client], or a server trait wired to an
[`axum::Router`][rustdoc-axum-router].

This book assumes you're comfortable reading Rust structs, enums, `Result`, and
`Cargo.toml` files. Whenever a section depends on an OpenAPI feature or a convention
specific to `oas3-gen`, we'll explain it before we use it.

## What `oas3-gen` Generates

An OpenAPI document describes an API's operations along with the data those operations
accept and return. Starting from that document, `oas3-gen` can:

- Generate structs, enums, and type aliases from your schemas, including `oneOf` and
  `anyOf` unions with or without discriminators.
- Derive [`serde::Serialize`][rustdoc-serde-serialize] and
  [`serde::Deserialize`][rustdoc-serde-deserialize] on each type only in the directions
  the API actually uses it.
- Check supported schema constraints, including lengths, numeric ranges, regular
  expressions, and `multipleOf`, with [`validator::Validate`][rustdoc-validate].
- Build an asynchronous `reqwest` client with typed request and response types.
- Build an Axum router and a service trait that you implement for your server.
- Send and receive JSON, form, multipart, plain-text, and binary bodies using the media
  types your operations declare.
- Stream Server-Sent Events for `text/event-stream` responses, reading them as an async
  stream on the client and sending them from your service on the server.
- Handle API keys (in headers, query parameters, or cookies) and bearer tokens declared
  by `apiKey` and `http` bearer security schemes.
- Generate optional `bon` builders for schemas and requests when you pass
  `--enable-builders`.

## Requirements

You'll need Rust 1.89 or later and an OpenAPI 3.1.x specification. `oas3-gen` accepts
both JSON files (`.json`) and YAML files (`.yaml` or `.yml`). The examples in this book
use JSON, and every option works the same way with YAML input.

## Installation

To install the `oas3-gen` command-line tool from crates.io, run:

```bash
cargo install oas3-gen
```

If you'd rather build from a checkout of the repository, clone it and build in release
mode:

```bash
git clone https://github.com/eklipse2k8/oas3-gen
cd oas3-gen
cargo build --release
```

That puts the compiled binary in `target/release/`. While working inside the repository,
you can also run the tool directly with `cargo run --`, passing the same arguments shown
with `oas3-gen` below.

## Quick Start

Let's generate our first file. These commands assume you have an OpenAPI document named
`api.json` in your current directory. If you don't have one yet, this repository
includes `fixtures/petstore.json`, a pet store specification we'll use throughout the
book; substitute that path for `api.json` to follow along.

Start by generating data types alone:

```bash
oas3-gen generate types -i api.json -o types.rs
```

Here, `-i` names the input specification and `-o` names the output file. Running this
command writes the structs, enums, and type aliases used by your API's operations into
`types.rs`.

If you want an HTTP client alongside those types, switch the mode to `client`:

```bash
oas3-gen generate client -i api.json -o client.rs
```

That places both the types and the client in `client.rs`. As an API grows, keeping the
types and client in separate files is often easier to navigate. Switch to `client-mod`
and pass a directory to `-o`:

```bash
oas3-gen generate client-mod -i api.json -o src/api/
```

This creates `types.rs`, `client.rs`, and `mod.rs` inside `src/api/`. To generate a
server instead, use `server-mod`:

```bash
oas3-gen generate server-mod -i api.json -o src/server/
```

Server output creates `types.rs`, `server.rs`, and `mod.rs`. You then implement the
generated service trait to provide the behavior for each endpoint.

Each command above generates source files you include in an existing Rust project. If
you'd like a self-contained crate with its own `Cargo.toml` instead, add `--workspace`
to `client-mod` or `server-mod`.
[Generating a Separate Crate](./client-generation.md#generating-a-separate-crate) walks
through what that creates and how to depend on it.

## How This Book Is Organized

You don't have to read the chapters in strict order. If you want to get an application
running first, start with the walkthroughs in the User Guide:

- [Client Generation](./client-generation.md) walks through generating a client,
  configuring credentials, calling operations, decoding responses, and reading event
  streams.
- [Server Generation](./server-generation.md) shows how to implement the generated
  service trait, connect its Axum router, handle incoming credentials and bodies, and
  stream events.
- [Builder Pattern](./builders.md) compares struct literals with `--enable-builders`
  and explains which checks happen at compile time versus runtime.

When you want exact rules or need to look up a flag, turn to the Reference chapters:

- [Generation Options](./generation-options.md) covers output layouts, crate manifests,
  visibility, operation and schema filtering, naming overrides, and known limitations.
- [Schemas and Types](./schema-types.md) covers type mappings, identifier naming,
  collections, defaults, [field validation](./schema-types.md#field-validation), OData
  handling, and custom Serde adapters.
- [Enums and Unions](./enum-types.md) covers enum deduplication, variant ordering,
  numeric and mixed enums, discriminated and untagged unions, non-exhaustive enums, and
  constructor helpers.
- [HTTP Requests and Responses](./http.md) covers parameters, security schemes,
  multipart form encoding, response types, headers, and media types.

## License

`oas3-gen` is available under the MIT license.

[rustdoc-axum-router]: https://docs.rs/axum/0.8.9/axum/struct.Router.html
[rustdoc-reqwest-client]: https://docs.rs/reqwest/0.13.5/reqwest/struct.Client.html
[rustdoc-serde-deserialize]: https://docs.rs/serde/1.0.230/serde/trait.Deserialize.html
[rustdoc-serde-serialize]: https://docs.rs/serde/1.0.230/serde/trait.Serialize.html
[rustdoc-validate]: https://docs.rs/validator/0.21.0/validator/trait.Validate.html

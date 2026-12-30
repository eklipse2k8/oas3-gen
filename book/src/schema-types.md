# Schemas and Types

OpenAPI schemas describe the shape of the data your API exchanges. In this chapter,
we'll look at how `oas3-gen` turns those schemas into Rust types: how primitives and
formats map to Rust types, how names are sanitized into valid identifiers, which
collections the generator chooses, how defaults and `const` properties behave during
deserialization, how schema constraints become validation attributes, and how to handle
OData metadata or custom Serde adapters. For enums and `oneOf`/`anyOf` unions, continue
to [Enums and Unions](./enum-types.md).

Unless noted otherwise, examples come from `fixtures/petstore.json` and omit imports,
unrelated fields, and some attributes. Commands run from a checkout of this repository;
if you installed the binary, replace `cargo run --` with `oas3-gen` and pass your own
document in place of `spec.json` or `petstore.json`.

- [Basic Type Mapping](#basic-type-mapping)
- [Generated Names](#generated-names)
- [Ordering and Collections](#ordering-and-collections)
- [Field Defaults](#field-defaults)
- [Constant Properties](#constant-properties)
- [Field Validation](#field-validation)
- [OData Support](#odata-support)
- [Type Customization](#type-customization)

## Basic Type Mapping

Before diving into naming and options, it helps to know which Rust type each OpenAPI
primitive and format becomes:

| OpenAPI schema | Generated Rust type |
|---|---|
| `type: string` | [`String`][rustdoc-string] |
| `type: string`, `format: date` | [`jiff::civil::Date`][rustdoc-jiff-date] |
| `type: string`, `format: date-time` | [`jiff::Timestamp`][rustdoc-jiff-timestamp] |
| `type: string`, `format: time` | [`jiff::civil::Time`][rustdoc-jiff-time] |
| `type: string`, `format: duration` | [`jiff::SignedDuration`][rustdoc-jiff-duration] |
| `type: string`, `format: uuid` | [`uuid::Uuid`][rustdoc-uuid] |
| `type: string`, `format: byte` | [`Vec<u8>`][rustdoc-vec] with `serde_with::base64::Base64` |
| `type: string`, `format: binary` | [`Vec<u8>`][rustdoc-vec] |
| `type: integer` (default or `int64`) | `i64` (`int8`–`int64` and `uint8`–`uint64` map to the matching signed or unsigned integer) |
| `type: number` (default or `double`) | `f64` (`float` maps to `f32`) |
| `type: boolean` | `bool` |
| `type: array` | [`Vec<T>`][rustdoc-vec], or [`indexmap::IndexSet<T>`][rustdoc-indexmap-set] with `uniqueItems: true` and a hashable `T` |
| `type: object` with `additionalProperties` only | [`indexmap::IndexMap<String, T>`][rustdoc-indexmap-map] |
| Untyped schema or empty `type: object` | [`serde_json::Value`][rustdoc-serde-json-value] |

Properties that aren't listed in `required`, or that allow `null` (such as
`"type": ["string", "null"]`), are wrapped in [`Option<T>`][rustdoc-option]. A schema
property marked `deprecated: true` (such as `Pet.tag` in the petstore) carries Rust's
`#[deprecated]` attribute on its generated field.

A component with a `oneOf` or `anyOf` that wraps a single reference or primitive
becomes an alias for that type. For example, `oneOf: [{ $ref: Pet }]` names `Pet`,
while `anyOf: [{ $ref: Pet }, { type: null }]` names `Option<Pet>`. A single `const`
branch produces a one-variant enum.

A missing component reference becomes `serde_json::Value`, including in JSON request
and response bodies. In a union, this branch moves to the end because it accepts any
value. A discriminator mapping to a missing component is ignored. Both cases produce
a warning with the location and the missing name.

## Generated Names

OpenAPI allows schema, property, and enum names that aren't valid Rust identifiers or
that would collide with keywords and prelude items. When that happens, `oas3-gen`
adjusts the Rust identifier according to these rules:

| Name in the specification | Generated name | Reason |
|---|---|---|
| A property named after a keyword, such as `type` or `match` | `r#type` | Rust keywords require the raw identifier prefix |
| A property named `crate`, `self`, or `super` | `crate_`, `self_`, `super_` | These keywords cannot be raw identifiers |
| A property starting with a digit, such as `2fa` | `_2fa` | Rust identifiers cannot start with a digit |
| An optional property named `errors`, `err`, or `entry` whose validation uses a variable of that name | `errors_`, `err_`, `entry_` | The `validator` derive would confuse the field with its own variable |
| A schema named after a prelude item, such as `Option` or `Vec` | `OptionType` | Avoids shadowing standard prelude types |
| A schema whose Rust name another, different schema already has, such as `fields` next to `Fields` | `Fields2` | Each schema needs its own type |
| A schema named `Self` | `SelfType` | `Self` cannot be a raw identifier |
| A schema named `S` | `SType` | Generated server handlers reserve `S` for the service type |
| A schema starting with a digit, such as `123Response` | `T123Response` | Rust identifiers cannot start with a digit |

Whenever a property's Rust name differs from its OpenAPI name, the generator adds
`#[serde(rename = "...")]` so JSON serialization keeps the original wire name. Enum
variants follow the same identifier rules as schema names. For example, the enum string
`"self"` becomes `SelfType`.

## Ordering and Collections

By default, `oas3-gen` preserves the order in which schemas, struct fields, enum
variants, operations, and header constants appear in your OpenAPI document. You can
sort enum variants independently with [`--enum-layout`](./enum-types.md#enum-layout).

The generator also chooses runtime collection types that preserve insertion order:

- Map schemas (`additionalProperties`) become
  [`indexmap::IndexMap<String, T>`][rustdoc-indexmap-map].
- Arrays with `uniqueItems: true` become
  [`indexmap::IndexSet<T>`][rustdoc-indexmap-set] when `T` is `Eq + Hash`: strings,
  integers, booleans, dates, UUIDs, untyped JSON values, and enums whose variants hold only
  such types. An enum that a set holds derives `Eq` and `Hash` to qualify. Arrays of
  structs, floats, or maps stay [`Vec<T>`][rustdoc-vec], because those element types can't
  be hashed.

In the petstore's `Pet` struct, `tags` declares `uniqueItems: true` and becomes
`Option<indexmap::IndexSet<String>>`, while `vaccinations` becomes
`Option<indexmap::IndexMap<String, Vec<VaccineRecord>>>`. If you're including generated
modules in an existing crate, add `indexmap` with its `serde` feature to your
`Cargo.toml` (workspace crate output adds it automatically).

A `uniqueItems` set field also receives a `serde_with::SetPreventDuplicates` adapter so
that deserializing a JSON array with duplicate entries fails instead of silently
dropping the duplicates:

```rust
#[serde_as(as = "Option<serde_with::SetPreventDuplicates<_>>")]
pub tags: Option<indexmap::IndexSet<String>>,
```

If you'd rather avoid the `indexmap` dependency or don't need insertion order preserved
across round trips, pass `--no-ordered-collections`:

```text
--no-ordered-collections
```

With `--no-ordered-collections`, maps become
[`std::collections::HashMap<String, T>`][rustdoc-hashmap] and `uniqueItems` arrays
become plain [`Vec<T>`][rustdoc-vec] (which no longer rejects duplicate elements).
Declaration order in the generated Rust files (fields, variants, and methods) stays
unchanged.

## Field Defaults

When an OpenAPI property declares a `default` value, `oas3-gen` wires it into both Rust
construction and Serde deserialization. Each defaulted field gets a `#[default(...)]`
attribute for the struct's [`Default`][rustdoc-default] implementation, and the struct
as a whole gets `#[serde(default)]` so Serde fills missing JSON fields from `Default`.

Let's look at the petstore's `Order` schema (trimmed here to four properties). It
requires `petId` and supplies defaults for `quantity` and `complete`:

```json
"Order": {
  "type": "object",
  "required": ["petId"],
  "properties": {
    "id": { "type": "integer", "format": "int64", "readOnly": true },
    "petId": { "type": "string", "format": "uuid" },
    "quantity": { "type": "integer", "format": "int32", "minimum": 1, "maximum": 10, "default": 1 },
    "complete": { "type": "boolean", "default": false }
  }
}
```

Here is the generated `Order` struct (shown for server output without client-side null
adapters; see [Missing and Null Fields](#missing-and-null-fields) below):

```rust
#[serde(default)]
pub struct Order {
    pub id: Option<i64>,
    #[serde(rename = "petId")]
    pub pet_id: uuid::Uuid,
    #[validate(range(min = 1i32, max = 10i32))]
    #[default(Some(1i32))]
    pub quantity: Option<i32>,
    /* ... */
    #[default(Some(false))]
    pub complete: Option<bool>,
}
```

Deserializing `{"petId": "..."}` populates `quantity` with `Some(1)` and `complete`
with `Some(false)`, matching `Order::default()`.

Because Serde's `#[serde(default)]` applies to the entire struct, it fills missing
required fields on that struct too, so JSON omitting `petId` deserializes `pet_id` as
the nil UUID instead of failing. Structs that have no `default` or `const` properties
don't receive `#[serde(default)]`, so missing required fields on those structs continue
to fail deserialization.

For how defaults work on untagged and nullable unions, see
[Union Defaults](./enum-types.md#union-defaults).

### Missing and Null Fields

Real-world APIs sometimes send `"petId": null` for a required field on a response
object. In client-side modes (`types`, `client`, and `client-mod`), whenever a
deserializable struct carries `#[serde(default)]`, `oas3-gen` also adds
`serde_with::DefaultOnNull` to each required field that doesn't declare its own
`default` or `const`:

```rust
#[serde_with::serde_as]
#[serde(default)]
pub struct Order {
    /* ... */
    #[serde_as(as = "serde_with::DefaultOnNull")]
    #[serde(rename = "petId")]
    pub pet_id: uuid::Uuid,
    /* ... */
}
```

Now both an omitted `petId` and `"petId": null` deserialize into the nil UUID on the
client. If a field already uses another `serde_as` adapter, `DefaultOnNull` wraps it
(for instance, `serde_with::DefaultOnNull<serde_with::base64::Base64>`). Required
fields with their own schema `default` or `const` keep rejecting `null`, because
`DefaultOnNull` would substitute the Rust type's default instead of the schema's
default. Server output (`server-mod`) doesn't add `DefaultOnNull`, so servers keep
rejecting `null` in required request fields.

### Defaults Beside References

OpenAPI 3.1 lets a property declare a `default` right next to its `$ref`. When that
reference points to an enum, a `const`, or a union, the property uses its own `default`
instead of the referenced schema's default. The petstore's `ChatPreference` schema does
this on `fallback`:

```json
"fallback": { "$ref": "#/components/schemas/ChatModel", "default": "chat-1.1" }
```

The generated field becomes
`#[default(Some(ChatModel::Chat11))] pub fallback: Option<ChatModel>`, and the struct
gets `#[serde(default)]` as usual. The same rule works for a union of `const` values,
where `"default": "slow"` resolves to `#[default(Some(Mode::Slow))]`.

If a `$ref` points to another kind of schema (such as an object), or if the `default`
value doesn't match any variant of the referenced enum or union, the generator skips
emitting `#[default(...)]` so the field falls back to its ordinary `Default` rather
than silently picking an unrelated variant.

## Constant Properties

A property with a `const` keyword, or an `enum` listing only one value, uses that value
as its `Default`, and triggers `#[serde(default)]` on its struct so missing values are
filled in during deserialization. For example, the optional `object` property of
`ChatPreference` generates:

```rust
pub struct ChatPreference {
    /* ... */
    #[default(Some("chat.preference".to_string()))]
    pub object: Option<String>,
    /* ... */
}
```

If a JSON payload omits `object`, Serde fills in `Some("chat.preference".to_string())`.
If the payload supplies a different string, Serde preserves the string it received; a
`const` property provides a default value rather than rejecting mismatched input during
deserialization.

## Field Validation

OpenAPI schemas often express data constraints such as string lengths, numeric bounds,
and regular expressions. `oas3-gen` converts the constraints it supports into
[`validator`][rustdoc-validate] attributes on the generated fields so calling
`validate()` checks them at runtime:

| Schema keyword | Generated `#[validate(...)]` attribute |
|---|---|
| `minLength`, `maxLength` on a string | `length(min = ..., max = ...)` |
| `minItems`, `maxItems` on an array or set | `length(min = ..., max = ...)` |
| `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum` | `range(...)` |
| `pattern` | `regex(path = ...)`, pointing to a generated `static` regex |
| `format: email` | `email` |
| `format: uri` or `format: url` | `url` |
| `multipleOf` | `custom(function = ...)`, calling a helper in `oas3-gen-support` |
| A property whose own type derives `Validate` | `nested` |

Any required string field that doesn't declare `minLength` also receives
`length(min = 1)` so empty strings fail validation. Strings with a typed format
(`date`, `date-time`, `time`, `duration`, `uuid`, `byte`, or `binary`) don't receive
string length or pattern checks.

Here is an excerpt from the petstore's `CollarTelemetry` struct showing several of
these attributes together:

```rust
pub struct CollarTelemetry {
    #[serde(rename = "collarId")]
    #[validate(length(min = 1u64), regex(path = "REGEX_COLLAR_TELEMETRY_COLLAR_ID"))]
    pub collar_id: String,
    /* ... */
    /// Latitude and longitude
    #[validate(length(min = 2u64, max = 2u64))]
    pub location: Vec<f64>,
    /* ... */
    /// Validation: Must be a multiple of 5
    #[serde(rename = "batteryPercent")]
    #[validate(
        range(min = 0i32, max = 100i32),
        custom(function = oas3_gen_support::multiple_of::<5>)
    )]
    pub battery_percent: Option<i32>,
    /* ... */
    #[serde(rename = "ownerEmail")]
    #[validate(email)]
    pub owner_email: Option<String>,
    /* ... */
}
```

Here, `collar_id` is a required string with a `pattern`, so it gets both a minimum
length and a regex check, while `battery_percent` combines range bounds with
`multipleOf: 5`. Non-object request bodies keep their constraints too: `setPetNotes`
declares a `text/plain` body with `maxLength: 2000`, so `SetPetNotesRequest.body` gets
`length(max = 2_000u64)`.

### Multiples

Supported `multipleOf` constraints delegate to helper functions in `oas3-gen-support`
and report failures under the validation error code `multiple_of`:

- Integer fields call `multiple_of::<N>`, checking exact divisibility by `N`. With
  `multipleOf: 5`, `batteryPercent` accepts `85` and rejects `87`.
- Floating-point (`f32` and `f64`) fields call
  `multiple_of_ratio::<NUMERATOR, DENOMINATOR>`, expressing the multiple as a reduced
  fraction, so `multipleOf: 0.25` becomes `multiple_of_ratio::<1, 4>`.

Floating-point multiples require a little care because binary floats can't represent
decimals like `0.1` exactly. `multiple_of_ratio` accepts a value if rounding the
nearest multiple of the fraction to the field's float type equals the value itself, or
if dividing by the fraction lands within `1e-9` of an integer (which absorbs
accumulated arithmetic error). That means `0.3`, `0.1 + 0.2`, and the sum of one
hundred `0.1`s all pass `multipleOf: 0.1`, while `0.35` fails. At magnitudes where
adjacent representable floats are farther apart than the multiple, every float rounds
to a multiple, so an `f32` with `multipleOf: 0.1` accepts `1_100_000.125`.

Every `multipleOf` keyword also adds a doc comment line such as
`Validation: Must be a multiple of 5`. Two cases get only that doc comment and no
runtime check:

- A fractional multiple on an integer field, such as `multipleOf: 0.5`.
- A multiple whose reduced numerator or denominator doesn't fit in a
  [`u32`][rustdoc-u32], such as `1e-20`.

### When Validation Runs

`oas3-gen` derives [`Validate`][rustdoc-validate] only on types that can be sent as
input, such as request structs and request bodies. Schemas that only appear in
responses (such as `Pet` on a client) omit validation attributes.

When `validate()` actually runs depends on how you use the generated code: request
builders call it inside `build()` (see [Builder Pattern](./builders.md)), generated
client methods call it before sending a request (see
[Making a Request](./client-generation.md#making-a-request)), and on a generated server
you decide whether to call `request.validate()` inside your service methods (see
[Receiving Request Parameters](./server-generation.md#receiving-request-parameters)).

## OData Support

Some OData APIs list metadata fields like `@odata.type` or `@odata.id` in `required`
even though the server omits them from responses. Pass `--odata-support` to generate
those fields as `Option<T>` instead:

```text
--odata-support
```

This rule applies to properties whose names start with `@odata.` on concrete object
schemas: schemas that don't declare a `discriminator` and aren't built with `allOf`.

### Input Schema

Suppose a schema marks `id` and two OData metadata properties as required:

```json
{
  "type": "object",
  "properties": {
    "id": { "type": "string" },
    "@odata.type": { "type": "string" },
    "@odata.id": { "type": "string" }
  },
  "required": ["id", "@odata.type", "@odata.id"]
}
```

### Default (OData Support Disabled)

Without `--odata-support`, all three fields are required `String`s, so deserializing a
response that leaves out `@odata.type` or `@odata.id` fails:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entity {
    pub id: String,
    #[serde(rename = "@odata.type")]
    pub odata_type: String,
    #[serde(rename = "@odata.id")]
    pub odata_id: String,
}
```

### With `--odata-support`

With the flag enabled, both `@odata.*` fields become optional while `id` stays
required:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entity {
    pub id: String,
    #[serde(rename = "@odata.type")]
    pub odata_type: Option<String>,
    #[serde(rename = "@odata.id")]
    pub odata_id: Option<String>,
}
```

Now responses that omit `@odata.type` or `@odata.id` deserialize with `None`.

## Type Customization

Sometimes an API formats timestamps, dates, or UUIDs in a non-standard way, such as
Unix epoch seconds instead of RFC 3339 strings. Pass `--customize` to attach a custom
`serde_with` adapter via [`#[serde_as]`][rustdoc-serde-as] while keeping the same Rust
field type:

```text
-c, --customize <TYPE=PATH>
```

These keys select the built-in format types you can customize:

| Key | OpenAPI format | Rust field type |
|---|---|---|
| `date_time` | `date-time` | [`jiff::Timestamp`][rustdoc-jiff-timestamp] |
| `date` | `date` | [`jiff::civil::Date`][rustdoc-jiff-date] |
| `time` | `time` | [`jiff::civil::Time`][rustdoc-jiff-time] |
| `duration` | `duration` | [`jiff::SignedDuration`][rustdoc-jiff-duration] |
| `uuid` | `uuid` | [`uuid::Uuid`][rustdoc-uuid] |

By default, `jiff` serializes timestamps as UTC RFC 3339 strings and durations as
ISO 8601 strings such as `PT1.5S`.

Suppose your crate defines `DateTimeAdapter` and `DateAdapter` implementing
[`serde_with::SerializeAs`][rustdoc-serialize-as] and/or
[`serde_with::DeserializeAs`][rustdoc-deserialize-as] as needed by your fields. Repeat
`-c` to apply both:

```bash
cargo run -- generate types -i petstore.json -o types.rs \
  -c date_time=crate::DateTimeAdapter \
  -c date=crate::DateAdapter
```

### Default (No Customization)

In the petstore, `CollarTelemetry` has a required `recordedAt` timestamp and an
optional `recordedOn` date. Without `-c`, they use `jiff`'s standard Serde
implementations:

```rust
pub struct CollarTelemetry {
    /* ... */
    #[serde(rename = "recordedAt")]
    pub recorded_at: jiff::Timestamp,
    #[serde(rename = "recordedOn")]
    pub recorded_on: Option<jiff::civil::Date>,
    /* ... */
}
```

### With a Date-Time Adapter

Passing `-c date_time=crate::DateTimeAdapter` adds `#[serde_with::serde_as]` to the
struct and attaches your adapter to `recorded_at`, leaving `recorded_on` untouched:

```rust
pub struct CollarTelemetry {
    /* ... */
    #[serde_as(as = "crate::DateTimeAdapter")]
    #[serde(rename = "recordedAt")]
    pub recorded_at: jiff::Timestamp,
    #[serde(rename = "recordedOn")]
    pub recorded_on: Option<jiff::civil::Date>,
    /* ... */
}
```

### Handling Optional and Array Fields

You only write the adapter for a single value; `oas3-gen` automatically wraps it in
[`Option`][rustdoc-option] or [`Vec`][rustdoc-vec] to match the field's shape. On
`AdoptionRequest`, the optional `homeVisit` timestamp becomes:

```rust
pub struct AdoptionRequest {
    /* ... */
    #[serde_as(as = "Option<crate::DateTimeAdapter>")]
    #[serde(rename = "homeVisit")]
    pub home_visit: Option<jiff::Timestamp>,
}
```

An array of timestamps gets `Vec<crate::DateTimeAdapter>`, and an optional array gets
`Option<Vec<crate::DateTimeAdapter>>`.

[rustdoc-default]: https://doc.rust-lang.org/std/default/trait.Default.html
[rustdoc-deserialize-as]: https://docs.rs/serde_with/3.25.0/serde_with/trait.DeserializeAs.html
[rustdoc-hashmap]: https://doc.rust-lang.org/std/collections/struct.HashMap.html
[rustdoc-indexmap-map]: https://docs.rs/indexmap/2.15.0/indexmap/map/struct.IndexMap.html
[rustdoc-indexmap-set]: https://docs.rs/indexmap/2.15.0/indexmap/set/struct.IndexSet.html
[rustdoc-jiff-date]: https://docs.rs/jiff/1.1.1/jiff/civil/struct.Date.html
[rustdoc-jiff-duration]: https://docs.rs/jiff/1.1.1/jiff/struct.SignedDuration.html
[rustdoc-jiff-time]: https://docs.rs/jiff/1.1.1/jiff/civil/struct.Time.html
[rustdoc-jiff-timestamp]: https://docs.rs/jiff/1.1.1/jiff/struct.Timestamp.html
[rustdoc-option]: https://doc.rust-lang.org/std/option/enum.Option.html
[rustdoc-serde-as]: https://docs.rs/serde_with/3.25.0/serde_with/attr.serde_as.html
[rustdoc-serde-json-value]: https://docs.rs/serde_json/1.0.157/serde_json/enum.Value.html
[rustdoc-serialize-as]: https://docs.rs/serde_with/3.25.0/serde_with/trait.SerializeAs.html
[rustdoc-string]: https://doc.rust-lang.org/std/string/struct.String.html
[rustdoc-u32]: https://doc.rust-lang.org/std/primitive.u32.html
[rustdoc-uuid]: https://docs.rs/uuid/1.30.0/uuid/struct.Uuid.html
[rustdoc-validate]: https://docs.rs/validator/0.21.0/validator/trait.Validate.html
[rustdoc-vec]: https://doc.rust-lang.org/std/vec/struct.Vec.html

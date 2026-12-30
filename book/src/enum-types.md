# Enums and Unions

OpenAPI uses enums and unions in two distinct ways: restricting a scalar value to a
fixed list (`enum`), or letting a value take one of several shapes (`oneOf` and
`anyOf`). `oas3-gen` models both with Rust enums.

We'll start with value enums (duplicate names, variant order, numbers, booleans, and
mixed JSON types) and then move on to unions: discriminated unions, untagged unions,
constant unions, non-exhaustive enums, and constructor helpers.

Most examples come from `fixtures/petstore.json`, with smaller standalone schemas where
they make a comparison clearer. Rust excerpts omit imports and unrelated definitions.
For struct fields, defaults, and validation, see [Schemas and Types](./schema-types.md).

- [Enum Mode](#enum-mode)
- [Enum Layout](#enum-layout)
- [Numeric-Backed Enums](#numeric-backed-enums)
- [Boolean and Mixed-Type Enums](#boolean-and-mixed-type-enums)
- [Discriminated Unions](#discriminated-unions)
- [Untagged Unions](#untagged-unions)
- [Constant Unions](#constant-unions)
- [Non-Exhaustive Enums](#non-exhaustive-enums)
- [Helper Methods](#helper-methods)

## Enum Mode

OpenAPI string enums can list values that turn into the same `PascalCase` Rust variant
name. For example, `"ACTIVE"` and `"active"` both become `Active`. Use `--enum-mode` to
choose whether `oas3-gen` merges colliding spellings, preserves them as distinct
variants, or accepts any ASCII letter casing when parsing:

```text
--enum-mode <MODE>
```

| Value | Behavior |
|---|---|
| `merge` (default) | Merge duplicates; the first spelling is canonical and the rest become Serde aliases |
| `preserve` | Keep every value as its own variant, adding numeric suffixes to collisions |
| `relaxed` | Merge duplicates and accept any ASCII letter case during parsing and deserialization |

### Input Schema

Let's compare all three modes against the same schema:

```json
{
  "type": "string",
  "enum": ["ACTIVE", "active", "Active", "PENDING"]
}
```

### Example: `--enum-mode merge`

In the default `merge` mode, values that share a Rust variant name collapse into one
variant. The first spelling becomes the canonical `#[serde(rename)]` used when
serializing, and the remaining spellings become `alias` entries for deserialization:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Status {
    #[serde(rename = "ACTIVE", alias = "active", alias = "Active")]
    Active,
    #[serde(rename = "PENDING")]
    Pending,
}
```

All three listed spellings of `"ACTIVE"` deserialize to `Status::Active`. However,
`"pending"` still fails to deserialize because the schema only listed `"PENDING"`.
Merging honors the exact spellings declared in the specification rather than making
every variant case-insensitive.

### Example: `--enum-mode preserve`

Choose `preserve` if your application needs to tell the different spellings apart.
Every listed value gets its own variant, with numeric suffixes resolving collisions:

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Status {
    #[serde(rename = "ACTIVE")]
    Active,
    #[serde(rename = "active")]
    Active1,
    #[serde(rename = "Active")]
    Active2,
    #[serde(rename = "PENDING")]
    Pending,
}
```

Now `"ACTIVE"`, `"active"`, and `"Active"` deserialize to `Status::Active`,
`Status::Active1`, and `Status::Active2`, letting you match and serialize each spelling
independently.

### Example: `--enum-mode relaxed`

Choose `relaxed` when an API sends values with unpredictable ASCII capitalization. The
generator merges duplicate variants and emits a [`FromStr`][rustdoc-from-str]
implementation that lowercases the input before matching. The
[`Deserialize`][rustdoc-serde-deserialize] implementation then reads a string and
parses it through `FromStr`:

```rust
#[derive(Debug, Clone, Serialize)]
pub enum Status {
    #[serde(rename = "ACTIVE", alias = "active", alias = "Active")]
    Active,
    #[serde(rename = "PENDING")]
    Pending,
}

impl core::str::FromStr for Status {
    type Err = String;
    fn from_str(s: &str) -> core::result::Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "pending" => Ok(Self::Pending),
            _ => Err(format!("unknown variant '{}', expected one of: {}", s, "ACTIVE, PENDING")),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Status {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}
```

Now both `"PENDING"` and `"pending"` deserialize into `Status::Pending`, alongside any
casing of `"ACTIVE"`. Serialization still emits the canonical wire name in
`#[serde(rename)]`. Because generated servers also parse header and cookie parameters
through `FromStr`, relaxed matching applies across JSON bodies, headers, and cookies
alike.

Notice the wildcard `_` arm in `FromStr`: by default, any unlisted string returns an
error. When an enum already declares a value that becomes a variant named `Unknown` or
`Other`, `relaxed` mode turns that wildcard arm into a fallback instead. Consider a
schema that includes `"unknown"`:

```json
{
  "type": "string",
  "enum": ["active", "inactive", "unknown"]
}
```

Now the wildcard arm returns `Ok(Self::Unknown)`:

```rust
impl core::str::FromStr for Status {
    type Err = String;
    fn from_str(s: &str) -> core::result::Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "inactive" => Ok(Self::Inactive),
            "unknown" => Ok(Self::Unknown),
            _ => Ok(Self::Unknown),
        }
    }
}
```

With this fallback, an unlisted value like `"paused"` parses into `Status::Unknown`
whether it arrives in a JSON body, header, or cookie. Because `Status::Unknown` doesn't
store the original text, serializing it writes `"unknown"`; if you want to keep the
original string for round trips, model the schema as a
[non-exhaustive enum](#non-exhaustive-enums) instead.

If an enum contains both `Unknown` and `Other`, whichever variant appears first in the
generated enum becomes the fallback. Neither `merge` nor `preserve` uses this fallback,
and numeric or boolean enums don't either.

## Enum Layout

Use `--enum-layout` to control the order in which variants appear in the generated Rust
file:

```text
--enum-layout <LAYOUT>
```

| Value | Behavior |
|---|---|
| `spec` (default) | Keep variants in the order they appear in the OpenAPI document |
| `sorted` | Sort variants alphabetically by Rust variant name |

`sorted` applies to value enums, discriminated unions, and `oneOf`/`anyOf` unions
(subject to the untagged union ordering rules in
[Variant Ordering](#variant-ordering)). HTTP response enums (`ApiResponse`) ignore this
flag and always stay in status-code order.

Sorting variants is useful when an upstream specification frequently reorders enum
values: keeping them alphabetical avoids noisy diffs when you regenerate.

Be aware that changing layout can change the fallback `Default` variant. For a value
enum deriving [`Default`][rustdoc-default], `oas3-gen` marks the variant matching the
schema's `default` keyword; when the schema has no `default`, it marks the first
declared variant. Switching to `sorted` moves whichever variant comes first
alphabetically into that slot.

### Input Schema

The petstore's `Species` schema lists values in domain order rather than alphabetical
order, omits `default`, and documents each entry using `x-enum-descriptions`:

```json
"Species": {
  "type": "string",
  "description": "Kinds of pets the store cares for",
  "enum": ["dog", "cat", "bird", "fish", "reptile", "small_mammal"],
  "x-enum-descriptions": [
    "a dog",
    "a cat",
    "a bird",
    "a fish",
    "a reptile",
    "a rabbit, guinea pig, or other small mammal"
  ]
}
```

### Example: `--enum-layout spec`

With the default `spec` layout, `Dog` stays first and receives `#[default]`:

```rust
/// Kinds of pets the store cares for
pub enum Species {
    /// a dog
    #[serde(rename = "dog")]
    #[default]
    Dog,
    /// a cat
    #[serde(rename = "cat")]
    Cat,
    /// a bird
    #[serde(rename = "bird")]
    Bird,
    /* ... */
    /// a rabbit, guinea pig, or other small mammal
    #[serde(rename = "small_mammal")]
    SmallMammal,
}
```

### Example: `--enum-layout sorted`

With `sorted`, `Bird` sorts first. Every variant keeps its wire name and doc comment,
while `#[default]` moves to `Bird`:

```rust
/// Kinds of pets the store cares for
pub enum Species {
    /// a bird
    #[serde(rename = "bird")]
    #[default]
    Bird,
    /// a cat
    #[serde(rename = "cat")]
    Cat,
    /// a dog
    #[serde(rename = "dog")]
    Dog,
    /* ... */
    /// a rabbit, guinea pig, or other small mammal
    #[serde(rename = "small_mammal")]
    SmallMammal,
}
```

## Numeric-Backed Enums

Enums aren't limited to strings. When a schema combines `enum` with `type: integer` or
`type: number`, or lists only numbers with no `type` at all (as the petstore's
`Priority`, `{ "enum": [1, 2, 3] }`, does), `oas3-gen` emits custom
[`Serialize`][rustdoc-serde-serialize] and [`Deserialize`][rustdoc-serde-deserialize]
implementations so values travel as JSON numbers rather than strings. Without an
explicit `type`, whole numbers use `i64` and any fractional value switches the enum to
`f64`.

Look at the petstore's `SampleRate` schema:

```json
"SampleRate": {
  "description": "Audio sample rate in Hz (integer-backed enum)",
  "type": "integer",
  "enum": [8000, 16000, 24000, 44100, 48000],
  "default": 24000
}
```

Each allowed number becomes a unit variant, `"default": 24000` marks `Value24000` with
`#[default]`, and custom [`serde::Serializer`][rustdoc-serde-serializer] and
[`serde::Deserializer`][rustdoc-serde-deserializer] implementations handle the JSON
numbers (reporting rejected inputs through [`serde::de::Error`][rustdoc-serde-de-error]):

```rust
/// Audio sample rate in Hz (integer-backed enum)
#[derive(Debug, Clone, PartialEq, Eq, Hash, oas3_gen_support::Default)]
pub enum SampleRate {
    Value8000,
    Value16000,
    #[default]
    Value24000,
    Value44100,
    Value48000,
}

impl serde::Serialize for SampleRate {
    fn serialize<S>(&self, serializer: S) -> core::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let value: i64 = match self {
            Self::Value8000 => 8000i64,
            /* ... */
            Self::Value48000 => 48000i64,
        };
        serializer.serialize_i64(value)
    }
}

impl<'de> serde::Deserialize<'de> for SampleRate {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = i64::deserialize(deserializer)?;
        match value {
            8000i64 => Ok(Self::Value8000),
            /* ... */
            _ => Err(serde::de::Error::custom(/* ... */)),
        }
    }
}
```

`SampleRate::Value8000` serializes as the JSON number `8000` and deserializes back to
`SampleRate::Value8000`; any number outside the list fails with an error naming the
valid values. Signed integer schemas use [`i64`][rustdoc-i64], unsigned integer formats
use [`u64`][rustdoc-u64], and `number` schemas use [`f64`][rustdoc-f64].

### Floating-Point Values

For floating-point enums, the generated deserializer reads an [`f64`][rustdoc-f64] and
matches its exact bit pattern via `to_bits()`. Here is an excerpt for the petstore's
`PlaybackRate` (`0.5`, `1.0`, `1.5`, and `2.0`):

```rust
impl<'de> serde::Deserialize<'de> for PlaybackRate {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = f64::deserialize(deserializer)?;
        match value.to_bits() {
            bits if bits == (0.5f64).to_bits() => Ok(Self::Value0_5),
            /* ... */
            _ => Err(serde::de::Error::custom(/* ... */)),
        }
    }
}
```

Because the Rust enum itself contains unit variants rather than `f64` fields, floating-point
enums still derive [`Eq`][rustdoc-eq] and [`Hash`][rustdoc-hash] and can be used as
map keys or set members.

## Boolean and Mixed-Type Enums

An `enum` array can also hold booleans or mix strings, numbers, and booleans in the
same list. Each variant keeps its original JSON type on the wire, so a boolean `true`
never turns into `"true"`.

The petstore's `Toggle` schema (`{ "type": "boolean", "enum": [true, false] }`)
generates `True` and `False` variants backed by JSON booleans:

```rust
impl<'de> serde::Deserialize<'de> for Toggle {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = bool::deserialize(deserializer)?;
        if value { Ok(Self::True) } else { Ok(Self::False) }
    }
}
```

When values span multiple JSON types, as in `ResponseQuality`
(`"enum": ["auto", 1, 0.5, true, 1e-6, 1e21, 18446744073709552000]`), each variant
serializes with its own JSON type, and deserialization reads a
[`serde_json::Value`][rustdoc-serde-json-value] to match against every listed entry:

```rust
impl serde::Serialize for ResponseQuality {
    fn serialize<S>(&self, serializer: S) -> core::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Value1 => serializer.serialize_i64(1i64),
            Self::Value0_5 => serializer.serialize_f64(0.5f64),
            Self::True => serializer.serialize_bool(true),
            /* ... */
        }
    }
}
```

Because query parameters and path segments always arrive as text, numeric and boolean
variants also accept strings that parse to their values: `"1"` matches `Value1`,
`"0.5"` matches `Value0_5`, and `"1e-6"` matches the variant for `0.000001`. Boolean
text matches exact lowercase by default, or any ASCII casing under
[`--enum-mode relaxed`](#example---enum-mode-relaxed) (so `"TRUE"` matches `True`).

Listed string variants are always checked before parsing text as a number or boolean.
In `["1", 1]`, the string `"1"` selects the string variant while the JSON number `1`
selects the numeric variant. When `"1"` isn't listed as a string variant, even a JSON
string `"1"` decodes into the numeric variant.

Finally, an explicit `type` on the schema takes precedence over the listed literals: if
a schema sets `"type": "string"`, every entry is treated as a string.

## Discriminated Unions

Now let's turn to unions (`oneOf` and `anyOf`), where a value can match one of several
schemas. When a `oneOf` declares an OpenAPI `discriminator`, one tag property inside
each object tells the deserializer which branch to pick.

In the petstore, `ContentBlock` discriminates on its `type` property (`"text"` maps to
`TextBlock`, `"image"` to `ImageBlock`, and so on). Here is an excerpt of the generated
enum:

```rust
/// A union of content block types with discriminator
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text(TextBlock),
    Image(ImageBlock),
    Code(CodeBlock),
    ToolUse(ToolUseBlock),
    ToolResult(ToolResultBlock),
}

impl<'de> serde::Deserialize<'de> for ContentBlock {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value.get("type").and_then(|v| v.as_str()) {
            Some("text") => {
                serde_json::from_value(value)
                    .map(Self::Text)
                    .map_err(serde::de::Error::custom)
            }
            /* ... */
            None => Err(serde::de::Error::missing_field("type")),
            Some(other) => { /* ... */ }
        }
    }
}
```

During deserialization, the enum reads the JSON object, inspects `"type"`, and decodes
directly into the matching variant's struct. Missing `"type"` returns a missing-field
error, and an unknown tag returns an error naming the unexpected value. Serialization
delegates to the inner struct, whose `const` `type` field supplies the tag (see
[Constant Properties](./schema-types.md#constant-properties)).

A discriminator mapping can use a reference or a component name. For example,
`"text": "#/components/schemas/TextBlock"` and `"text": "TextBlock"` select the same
variant. Numeric and boolean tags use their text in the mapping, so `"100"` matches
the number `100`. When two unions map different tags to the same object, its field
keeps the incoming value, as `Playmate.kind` does for `Visit` and `Outing`.

Branches omitted from the mapping use their own `const`, `enum`, or nested mapping.
If several branches share a tag, the enum tries them in order. With a partial mapping,
a referenced object that lists no tags can use its original component name. Without
a mapping, the union stays [untagged](#untagged-unions) if a referenced branch has
no tag or every branch lists the same tags.

When the tag is missing or unknown, the enum also tries branches that can't carry
a tag. The petstore's `Activity` accepts `"nap"`, `0`, and `true` alongside tagged
objects. Each constant keeps its JSON type, so `Activity::Value0` rejects `"0"`.

### Inferred Discriminators

Many OpenAPI specifications omit the `discriminator` keyword even when every branch
already fixes a shared property to a distinct string `const`. Look at the petstore's
`UsageCounterA` (trimmed of `title` and `default`):

```json
"UsageCounterA": {
  "type": "object",
  "required": ["output_tokens", "type"],
  "properties": {
    "output_tokens": { "type": "integer", "minimum": 0 },
    "type": { "type": "string", "const": "counter_a" }
  }
}
```

`UsageCounterB` has the same shape with `"const": "counter_b"`, and `UsageCounters`
combines them in an `anyOf` without a `discriminator`.

`oas3-gen` automatically infers a discriminator for a `oneOf` or `anyOf` whenever all
four of these conditions hold:

- No explicit `discriminator` is declared.
- There are at least two non-`null` branches, and every non-`null` branch is a `$ref`
  to an object schema.
- Every such branch requires the same property and fixes it to a string `const`.
- Every branch uses a distinct constant value.

When those conditions hold, the generator emits tag-based deserialization as if the
specification had written a `discriminator`:

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum UsageCounterUsageCounterKind {
    A(UsageCounterA),
    B(UsageCounterB),
}

impl<'de> serde::Deserialize<'de> for UsageCounterUsageCounterKind {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        match value.get("type").and_then(|v| v.as_str()) {
            Some("counter_a") => {
                serde_json::from_value(value)
                    .map(Self::A)
                    .map_err(serde::de::Error::custom)
            }
            Some("counter_b") => {
                serde_json::from_value(value)
                    .map(Self::B)
                    .map_err(serde::de::Error::custom)
            }
            /* ... */
        }
    }
}
```

With this in place, `{"type": "counter_b", "output_tokens": 3}` routes straight to
`UsageCounterUsageCounterKind::B` instead of trying each branch in turn. If any
condition isn't satisfied, such as when a branch is written inline instead of via
`$ref`, the union stays untagged.

## Untagged Unions

When a `oneOf` or `anyOf` has neither an explicit nor an inferred discriminator,
`oas3-gen` generates a `#[serde(untagged)]` enum. Serde deserializes untagged enums by
trying each variant from top to bottom until one succeeds.

### Variant Ordering

Because Serde tries untagged variants in declaration order, a greedy variant placed too
early would swallow inputs meant for more specific variants. To prevent that,
`oas3-gen` applies two ordering adjustments after `--enum-layout` sorting:

- Variants wrapping an array move to the front. In the petstore, `ArrayOrSingle` lists
  a `TextBlock` before an array of `TextBlock`s, so the generated enum puts `Array`
  first while keeping `#[default]` on `TextBlock`:

```rust
#[serde(untagged)]
pub enum ArrayOrSingle {
    Array(Vec<TextBlock>),
    #[default]
    TextBlock(TextBlock),
}
```

- Variants wrapping a plain `String` move to the end, because a plain `String` accepts
  every JSON string. Only a trailing `serde_json::Value`, which accepts anything, stays
  behind them. The petstore's `ChatModelChoice` lists `{ "type": "string" }`
  before `{ "$ref": "#/components/schemas/ChatModel" }`, yet the generated enum puts
  `ChatModel(ChatModel)` first so `"chat-1.0"` decodes as
  `ChatModel(ChatModel::Chat10)` rather than falling into `String`.

### Reading Unions from Text

A union whose variants each wrap one text-compatible value implements
[`Display`][rustdoc-display] and [`FromStr`][rustdoc-from-str] for paths, headers,
and cookies. Parsing tries each variant in order. If a string branch accepts any
text, a numeric branch must print back the original text, even through type aliases.
For example, the petstore's `PetTag` reads `"7"` as `Number(7)` and `"007"` as
`Text("007")`, preserving the leading zeros.

### Union Defaults

How does `Default` work on an untagged union?

When the schema sets a `default` that matches one of the union's variants, `oas3-gen`
emits an `impl Default` that constructs that exact variant (checking variants in the
same order Serde deserializes them). For example, `ContentRequest.image_size` declares
`"default": "auto_2K"`, which resolves to
`ContentRequestImageSize::Preset(ImageSizePreset::Auto2k)`. A string default can
likewise produce `Self::String("cheesecake".to_string())`.

When there is no usable schema default, `oas3-gen` chooses a fallback variant for
`Default` by picking the first variant whose `Default` implementation won't recurse
back into the union itself: constants, unit variants, arrays, nullable types, or
non-recursive payloads. That choice follows specification order (or alphabetical order
under `--enum-layout sorted`); moving array or `String` variants for deserialization
does not change which variant gets `#[default]`.

A *nullable* union (one that includes a `null` branch) without a usable schema default
doesn't implement `Default` on its own, and struct properties referencing it become
[`Option<T>`][rustdoc-option] even if the property is listed in `required`. If another
generated struct later needs that union to implement `Default`, the generator can still
derive it using the recorded non-recursive fallback variant.

### Nullable Arrays of Unions

Schemas often wrap an inline array in a nullable `anyOf` or `oneOf`, as `UsageCounters`
does in the petstore:

```json
"UsageCounters": {
  "anyOf": [
    {
      "type": "array",
      "items": {
        "anyOf": [
          { "$ref": "#/components/schemas/UsageCounterA" },
          { "$ref": "#/components/schemas/UsageCounterB" }
        ]
      }
    },
    { "type": "null" }
  ],
  "default": null
}
```

Rather than creating a wrapper enum around the array, `oas3-gen` keeps the shape clean:
`UsageCounters` becomes a type alias for a [`Vec`][rustdoc-vec] of the item union, and
any field referencing it carries the nullability as an `Option` (as seen on
`ToolResultBlock.iterations`):

```rust
pub type UsageCounters = Vec<UsageCounterUsageCounterKind>;

pub struct ToolResultBlock {
    /* ... */
    pub iterations: Option<UsageCounters>,
    /* ... */
}
```

Any `anyOf` or `oneOf` that pairs a single inline array with `null` unwraps this way,
regardless of what type the array holds.

## Constant Unions

Sometimes an OpenAPI author writes a `oneOf` or `anyOf` where every branch is a `const`
so each allowed value can carry its own `description`. Because that describes the same
fixed set of values as an `enum` array, `oas3-gen` generates a regular value enum,
preserving each branch's description as a doc comment and marking any schema `default`
variant.

Here is the petstore's `ResponseKind`:

```json
"ResponseKind": {
  "description": "A union of constants, generated as a value enum",
  "anyOf": [
    { "type": "string", "const": "text", "description": "Plain text" },
    { "type": "string", "const": "json" }
  ],
  "default": "json"
}
```

```rust
/// A union of constants, generated as a value enum
pub enum ResponseKind {
    /// Plain text
    #[serde(rename = "text")]
    Text,
    #[serde(rename = "json")]
    #[default]
    Json,
}
```

Numeric and boolean constants keep their JSON types as in
[Boolean and Mixed-Type Enums](#boolean-and-mixed-type-enums), and a `null` branch
makes the referencing property optional instead of adding a variant.

A union can also combine `const` branches with payload branches like objects or
freeform strings. In that case, the `const` variants stay tagged and come first so
they match their exact wire values, while only the payload variants carry
`#[serde(untagged)]`. In the petstore, `UsageChoice` combines `"auto"`, a `Usage`
object, and a freeform string:

```rust
pub enum UsageChoice {
    #[serde(rename = "auto")]
    #[default]
    Auto,
    #[serde(untagged)]
    Usage(Usage),
    #[serde(untagged)]
    String(String),
}
```

`"auto"` round-trips as `UsageChoice::Auto`, a JSON object becomes `UsageChoice::Usage`,
and any other string becomes `UsageChoice::String`.

## Non-Exhaustive Enums

APIs often want to document known string values while still accepting new values the
server may introduce later. In OpenAPI, this is written as an `anyOf` pairing a string
enum with `{ "type": "string" }`. `oas3-gen` recognizes this pattern and emits a single
enum with named variants for the known values plus a catch-all `Other(String)` variant.

In the petstore, `ChatModelId` pairs a freeform string with the `ChatModel` enum
(`chat-1.0` and `chat-1.1`):

```json
"ChatModelId": {
  "description": "A listed chat model or any other model name",
  "anyOf": [{ "type": "string" }, { "$ref": "#/components/schemas/ChatModel" }]
}
```

The generated enum carries `#[non_exhaustive]` and includes every listed value directly:

```rust
/// A listed chat model or any other model name
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, oas3_gen_support::Default)]
#[non_exhaustive]
pub enum ChatModelId {
    #[serde(rename = "chat-1.0")]
    #[default]
    Chat10,
    #[serde(rename = "chat-1.1")]
    Chat11,
    #[serde(untagged)]
    Other(String),
}
```

Notice that `ChatModel` itself remains exhaustive; copying the variants into
`ChatModelId` means fields typed `ChatModel` still reject unknown values while fields
typed `ChatModelId` accept them.

During deserialization, Serde checks the named variants first, so `"chat-1.0"` becomes
`ChatModelId::Chat10`. Any unrecognized string, such as `"chat-2.0"`, lands in
`ChatModelId::Other("chat-2.0".to_string())` instead of failing. Because `Other` is
`#[serde(untagged)]`, serializing it writes the raw string back unchanged, and
[`Display`][rustdoc-display] formats the same string. The enum still derives
[`Eq`][rustdoc-eq] and [`Hash`][rustdoc-hash].

Watch out for one subtlety: `ChatModelId::Other("chat-1.0".to_string())` serializes the
same as `ChatModelId::Chat10`, yet `==` treats them as unequal. When converting a
dynamic string from user input or configuration, use the generated `From<String>`
implementation rather than constructing `Other(...)` directly:

```rust
impl From<String> for ChatModelId {
    fn from(value: String) -> Self {
        match value.as_str() {
            "chat-1.0" => Self::Chat10,
            "chat-1.1" => Self::Chat11,
            _ => Self::Other(value),
        }
    }
}
```

`ChatModelId::from(name)` maps known strings to their named variants and everything
else to `Other`, so equality checks behave consistently.

The [`#[non_exhaustive]`][reference-non-exhaustive] attribute pays off when your
generated types live in their own crate (such as with
[workspace crate output](./generation-options.md#workspace-crate-output)). Callers in
other crates must include a wildcard arm when matching `ChatModelId`, so adding new
known values to the OpenAPI document later won't break downstream `match` expressions.
Inside the same crate, `#[non_exhaustive]` has no effect.

A few additional rules govern open string enums:

- Inline string enums (`{ "type": "string", "enum": ["chat-1.0", "chat-1.1"] }`) work
  the same as `$ref` enums.
- If a listed value already produces a variant named `Other` (for example, `"other"` in
  `ChatPreference.tier`), the catch-all variant becomes `Other2(String)` so both stay
  distinct.
- A schema `default` outside the known list still sets [`Default`][rustdoc-default]:
  `ChatPreference.tier` declares `"default": "flex"`, so `ChatPreferenceTier::default()`
  returns `ChatPreferenceTier::Other2("flex".to_string())`.
- Under [`--enum-mode relaxed`](#example---enum-mode-relaxed), known values and aliases
  match case-insensitively in both deserialization and `From<String>`, while unlisted
  strings land in `Other` preserving their original casing.
- Whenever the generator emits [`FromStr`][rustdoc-from-str] (for server parameters and
  response headers), `from_str` delegates to `From<String>`, so unrecognized values
  become `Other` rather than returning a parse error.
- Open enums apply only to all-string lists inside `anyOf`. Mixing numbers or booleans,
  or using `oneOf` instead of `anyOf`, produces a regular
  [untagged union](#untagged-unions) whose `String` variant is tried last.

## Helper Methods

By default, `oas3-gen` generates constructor helpers for eligible union variants:
variants wrapping a struct that implements [`Default`][rustdoc-default] with zero or
one required field, and variants wrapping a value enum (giving each enum value a
zero-argument helper such as `ChatModelChoice::chat10()`). If you'd rather construct
the inner values and enum variants yourself, pass `--no-helpers`:

```text
--no-helpers
```

### Default (Helpers Enabled)

On the petstore's `ContentBlock`, `TextBlock`, `ImageBlock`, and `CodeBlock` each have
one required field, so `ContentBlock` gets `text()`, `image()`, and `code()` helpers
that fill in the remaining fields (including the constant `type` tag) with
`..Default::default()`:

```rust
/// A union of content block types with discriminator
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text(TextBlock),
    Image(ImageBlock),
    Code(CodeBlock),
    ToolUse(ToolUseBlock),
    ToolResult(ToolResultBlock),
}

impl ContentBlock {
    #[must_use]
    pub fn text(text: String) -> Self {
        Self::Text(TextBlock {
            text,
            ..Default::default()
        })
    }
    #[must_use]
    pub fn image(source: Box<ImageSource>) -> Self {
        Self::Image(ImageBlock {
            source,
            ..Default::default()
        })
    }
    #[must_use]
    pub fn code(code: String) -> Self {
        Self::Code(CodeBlock {
            code,
            ..Default::default()
        })
    }
}
```

`ToolUseBlock` and `ToolResultBlock` require more than one field, so those variants
don't receive helper methods. Constructing a text block becomes:

```rust
let block = ContentBlock::text("Hello, world!".to_string());
```

### With `--no-helpers`

Passing `--no-helpers` omits the `impl ContentBlock` block and keeps only the enum
definition:

```rust
/// A union of content block types with discriminator
#[derive(Debug, Clone, PartialEq)]
pub enum ContentBlock {
    Text(TextBlock),
    Image(ImageBlock),
    Code(CodeBlock),
    ToolUse(ToolUseBlock),
    ToolResult(ToolResultBlock),
}
```

You then construct the struct and wrap it in the variant directly:

```rust
let block = ContentBlock::Text(TextBlock {
    text: "Hello, world!".to_string(),
    ..Default::default()
});
```

[reference-non-exhaustive]: https://doc.rust-lang.org/reference/attributes/type_system.html#the-non_exhaustive-attribute
[rustdoc-default]: https://doc.rust-lang.org/std/default/trait.Default.html
[rustdoc-display]: https://doc.rust-lang.org/std/fmt/trait.Display.html
[rustdoc-eq]: https://doc.rust-lang.org/std/cmp/trait.Eq.html
[rustdoc-f64]: https://doc.rust-lang.org/std/primitive.f64.html
[rustdoc-from-str]: https://doc.rust-lang.org/std/str/trait.FromStr.html
[rustdoc-hash]: https://doc.rust-lang.org/std/hash/trait.Hash.html
[rustdoc-i64]: https://doc.rust-lang.org/std/primitive.i64.html
[rustdoc-option]: https://doc.rust-lang.org/std/option/enum.Option.html
[rustdoc-serde-de-error]: https://docs.rs/serde/1.0.230/serde/de/trait.Error.html
[rustdoc-serde-deserialize]: https://docs.rs/serde/1.0.230/serde/trait.Deserialize.html
[rustdoc-serde-deserializer]: https://docs.rs/serde/1.0.230/serde/trait.Deserializer.html
[rustdoc-serde-json-value]: https://docs.rs/serde_json/1.0.157/serde_json/enum.Value.html
[rustdoc-serde-serialize]: https://docs.rs/serde/1.0.230/serde/trait.Serialize.html
[rustdoc-serde-serializer]: https://docs.rs/serde/1.0.230/serde/trait.Serializer.html
[rustdoc-u64]: https://doc.rust-lang.org/std/primitive.u64.html
[rustdoc-vec]: https://doc.rust-lang.org/std/vec/struct.Vec.html

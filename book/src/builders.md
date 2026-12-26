# Builder Pattern with `bon`

When you construct a generated struct with a struct literal, Rust requires a value for
every field, including `None` for optional fields you don't need. A *builder* lets you
set fields by name through method calls and finish with `build()`.

`oas3-gen` generates two kinds of builders. Schema builders return the struct directly,
while request builders also run validation and return a [`Result`][rustdoc-result]. In
this chapter, we'll enable builders, look at what changes in the generated code, and see
which mistakes the compiler catches versus which ones show up at runtime.

The examples come from the petstore fixture, `fixtures/petstore.json`. Its `NewPet`
schema holds the fields a caller sends when adding a pet: a required `name` and
`species`, plus five optional fields. Your own generated types will match the fields in
your specification. Code excerpts omit imports; place construction examples inside a
function, and give any function that uses `?` a compatible return type such as
[`anyhow::Result<()>`][rustdoc-anyhow-result].

- [Enabling Builders](#enabling-builders)
- [Adding `bon` to Your Project](#adding-bon-to-your-project)
- [What Changes in the Generated Code](#what-changes-in-the-generated-code)
- [A Side-by-Side Comparison](#a-side-by-side-comparison)
- [Using Builders in Tests](#using-builders-in-tests)
- [Combining with Other Flags](#combining-with-other-flags)
- [Trade-offs](#trade-offs)

Let's start by constructing a `NewPet` with an ordinary struct literal:

```rust
let pet = NewPet {
    name: "Biscuit".to_string(),
    species: Species::Dog,
    nickname: None,
    birth_date: None,
    weight_kg: None,
    microchip: None,
    tags: None,
};
```

Here we only want to supply a name and a species, yet we still have to list all five
optional fields as `None`. With builders enabled, we can write the same value like this:

```rust
let pet = NewPet::builder()
    .name("Biscuit".to_string())
    .species(Species::Dog)
    .build();
```

The builder fills in `None` for the optional fields we left out, and it won't let us
call `build()` until we've supplied both `name` and `species`.

## Enabling Builders

Pass `--enable-builders` when you generate code:

```bash
oas3-gen generate client-mod -i api.json -o src/api/ --enable-builders
```

This flag works with every generation mode: `types`, `client`, `client-mod`, and
`server-mod`. The generated code relies on the [`bon`][rustdoc-bon] crate to create the
builder methods.

## Adding `bon` to Your Project

If you're placing generated source files into an existing crate, add `bon` to that
crate's `Cargo.toml`:

```toml
[dependencies]
bon = { version = "3.10", features = ["implied-bounds"] }
```

The compiler needs `bon` to expand the generated builder attributes. If your crate
already depends on a compatible version, keep that entry (with the `implied-bounds`
feature enabled). When you generate a standalone crate with `--workspace`, the generator
writes this dependency for you; see
[Workspace Crate Output](./generation-options.md#workspace-crate-output).

## What Changes in the Generated Code

Enabling builders changes two kinds of generated types. Schema structs gain a
[`bon::Builder`][rustdoc-bon-builder] derive, and request structs gain a `new()`
constructor marked with `#[builder]`. Their call sites look alike, but their `build()`
methods behave differently.

### Schema Structs

Schema structs represent objects from your OpenAPI schemas. Without `--enable-builders`,
`NewPet` looks like this:

```rust
/// The fields a caller supplies when adding a pet.
#[serde_with::serde_as]
#[serde_with::skip_serializing_none]
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    validator::Validate,
    oas3_gen_support::Default
)]
pub struct NewPet {
    #[validate(length(min = 1u64, max = 64u64))]
    pub name: String,
    /// Kinds of pets the store cares for
    pub species: Species,
    pub nickname: Option<String>,
    #[serde(rename = "birthDate")]
    pub birth_date: Option<jiff::civil::Date>,
    #[serde(rename = "weightKg")]
    #[validate(range(max = 500.0, exclusive_min = 0.0))]
    pub weight_kg: Option<f64>,
    #[validate(regex(path = "REGEX_PET_MICROCHIP"))]
    pub microchip: Option<String>,
    #[serde_as(as = "Option<serde_with::SetPreventDuplicates<_>>")]
    #[validate(length(max = 10u64))]
    pub tags: Option<indexmap::IndexSet<String>>,
}
```

When we turn on `--enable-builders`, the only change is [`bon::Builder`][rustdoc-bon-builder]
at the end of the `derive` list:

```rust
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    validator::Validate,
    oas3_gen_support::Default,
    bon::Builder
)]
```

That derive generates `NewPet::builder()`. Let's set the optional weight along with the
required fields:

```rust
let pet = NewPet::builder()
    .name("Biscuit".to_string())
    .species(Species::Dog)
    .weight_kg(12.5)
    .build();
```

Notice that `weight_kg()` takes an [`f64`][rustdoc-f64] directly. The builder wraps it
in `Some` for us, and any optional setter we omit stays `None`.

Also notice that `build()` returns `NewPet` directly rather than a `Result`. Deriving
`bon::Builder` does not run [`validator::Validate::validate()`][rustdoc-validate-method].
Even though `NewPet` carries `#[validate]` attributes for `name`, `weight_kg`,
`microchip`, and `tags`, constructing the struct won't check them. To check those
constraints yourself, bring [`validator::Validate`][rustdoc-validate] into scope and
call `validate()`:

```rust
use validator::Validate;

pet.validate()?;
```

See [Field Validation](./schema-types.md#field-validation) for the full list of schema
constraints the generator turns into `#[validate]` attributes.

### Request Structs

Request structs group an operation's parameters into nested structs for path segments,
query strings, headers, cookies, and bodies. For example, `ShowPetByIdRequest` holds a
path struct and a header struct, and marks the headers for nested validation:

```rust
/// Get a pet
#[derive(Debug, Clone, validator::Validate, oas3_gen_support::Default)]
pub struct ShowPetByIdRequest {
    pub path: ShowPetByIdRequestPath,
    #[validate(nested)]
    pub header: ShowPetByIdRequestHeader,
}
```

With `--enable-builders`, the generator doesn't derive `bon::Builder` on the request
struct itself. Instead, it emits a `new()` constructor that accepts each individual
parameter, assembles the nested structs, and validates the result:

```rust
#[bon::bon]
impl ShowPetByIdRequest {
    /// Create a new request with the given parameters.
    #[builder]
    pub fn new(
        pet_id: uuid::Uuid,
        if_none_match: Option<String>,
        x_api_version: String,
    ) -> anyhow::Result<Self> {
        let request = Self {
            path: ShowPetByIdRequestPath { pet_id },
            header: ShowPetByIdRequestHeader {
                if_none_match,
                x_api_version,
            },
        };
        request.validate()?;
        Ok(request)
    }
}
```

The [`#[bon::bon]`][rustdoc-bon-attr] macro turns that `#[builder]` constructor into
`ShowPetByIdRequest::builder()` with setters for `pet_id`, `if_none_match`, and
`x_api_version`. When you call `build()`, it runs `new()`, including `request.validate()?`.
That's why a request builder returns a [`Result`][rustdoc-result] while a schema builder
returns its value directly.

Operations with query parameters, cookies, or request bodies work the same way: every
constructor parameter becomes a setter on the builder. For an
[`Option<T>`][rustdoc-option] parameter like `if_none_match`, you can pass a `T` or skip
the setter to leave it as `None`.

Server requests can also carry a `credentials` field for API keys or bearer tokens.
Their builders take the complete credentials struct through a `credentials()` setter.
Calling `build()` doesn't check whether a key is authorized; your service handles
authorization. [Constructing Requests in Tests](./server-generation.md#constructing-requests-in-tests)
shows how to build server requests in tests and explains how that differs from HTTP
extraction.

### Setter Names

Most setters have the exact same name as their field or parameter, with two exceptions:

| Field or parameter | Setter | Reason |
|---|---|---|
| `build` or `builder` | `build_value()`, `builder_value()` | `bon` reserves `build` and `builder` for its own methods |
| A name starting with a digit, such as `_2fa` | `value_2fa()` | `bon` strips leading underscores, and `2fa` isn't a valid identifier |

For example, an OpenAPI property named `2fa` becomes the struct field `_2fa`, and its
builder setter is `.value_2fa(...)`. Only the setter name changes; the field itself
keeps `_2fa`. See [Generated Names](./schema-types.md#generated-names) for how OpenAPI
names become Rust identifiers.

## A Side-by-Side Comparison

Let's build `ShowPetByIdRequest` both ways so we can compare them directly. Both
examples assume `pet_id` is a [`uuid::Uuid`][rustdoc-uuid], such as one parsed with
`Uuid::parse_str()`.

### Without Builders

With a struct literal, we construct each nested struct ourselves and then call
`validate()`:

```rust
use validator::Validate;

let request = ShowPetByIdRequest {
    path: ShowPetByIdRequestPath { pet_id },
    header: ShowPetByIdRequestHeader {
        if_none_match: None,
        x_api_version: "2026-10".to_string(),
    },
};
request.validate()?;
```

Constructing the struct alone doesn't check its constraints; the call to `validate()`
checks them afterward. Here, `x_api_version` must be nonempty because the generator adds
a minimum length of 1 to any required string whose schema doesn't specify length bounds.
A generated client also validates the request before sending it.

### With Builders

With the builder, we only name the two required parameters:

```rust
let request = ShowPetByIdRequest::builder()
    .pet_id(pet_id)
    .x_api_version("2026-10".to_string())
    .build()?;
```

The builder assembles `ShowPetByIdRequestPath` and `ShowPetByIdRequestHeader`, sets
`if_none_match` to `None`, and validates the request before returning it.

Notice how missing values and invalid values fail at different stages. `bon` tracks
which required setters you've called in the builder's type, a technique known as the
*typestate pattern*. If you leave out `.pet_id(...)` or `.x_api_version(...)`, calling
`.build()` fails to compile. By contrast, if you pass an empty string to
`.x_api_version("")`, the code compiles, and `.build()` returns a validation error at
runtime.

## Using Builders in Tests

Builders help in tests that only need to vary one or two fields at a time. Returning to
`NewPet` from the start of the chapter:

```rust
#[test]
fn test_new_pet_with_weight() {
    let pet = NewPet::builder()
        .name("Biscuit".to_string())
        .species(Species::Dog)
        .weight_kg(12.5)
        .build();

    assert_eq!(pet.weight_kg, Some(12.5));
}

#[test]
fn test_new_pet_without_weight() {
    let pet = NewPet::builder()
        .name("Mittens".to_string())
        .species(Species::Cat)
        .build();

    assert_eq!(pet.weight_kg, None);
}
```

The first test sets `weight_kg`, and the second leaves it out. Neither test has to write
`None` for `nickname`, `birth_date`, `microchip`, or `tags`.

Builders also isolate callers from some schema changes. When a later version of the
specification adds a new optional property, existing builder calls usually keep
compiling unchanged, whereas struct literals that name every field need an extra line.

## Combining with Other Flags

You can combine `--enable-builders` with any other generation option. For instance, to
restrict generated items to your crate and deserialize enum values without caring about
ASCII letter case, run:

```bash
oas3-gen generate client-mod -i api.json -o src/api/ \
    --enable-builders \
    --visibility crate \
    --enum-mode relaxed
```

The visibility setting applies to the generated structs and their builder constructors
alike, so `--visibility crate` keeps them visible throughout your crate. See
[Visibility](./generation-options.md#visibility) and
[Enum Mode](./enum-types.md#enum-mode) for details on those flags.

## Trade-offs

Because `bon` is a procedural macro crate, enabling builders adds compile-time macro
expansion work that scales with the number of generated schemas and operations.

Even with `--enable-builders` turned on, plain struct literals still work everywhere.
Reach for a builder when setting fields by name or flattening nested request structs
makes your code clearer, and use a struct literal when you'd rather see every field in
one place. If you don't plan to use builders, leave `--enable-builders` off to avoid
adding the `bon` dependency.

[rustdoc-anyhow-result]: https://docs.rs/anyhow/1.0.105/anyhow/type.Result.html
[rustdoc-bon]: https://docs.rs/bon/3.11.0/bon/
[rustdoc-bon-attr]: https://docs.rs/bon/3.11.0/bon/attr.bon.html
[rustdoc-bon-builder]: https://docs.rs/bon/3.11.0/bon/derive.Builder.html
[rustdoc-f64]: https://doc.rust-lang.org/std/primitive.f64.html
[rustdoc-option]: https://doc.rust-lang.org/std/option/enum.Option.html
[rustdoc-result]: https://doc.rust-lang.org/std/result/enum.Result.html
[rustdoc-uuid]: https://docs.rs/uuid/1.30.0/uuid/struct.Uuid.html
[rustdoc-validate]: https://docs.rs/validator/0.21.0/validator/trait.Validate.html
[rustdoc-validate-method]: https://docs.rs/validator/0.21.0/validator/trait.Validate.html#tymethod.validate

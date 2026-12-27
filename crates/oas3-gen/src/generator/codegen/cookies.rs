use proc_macro2::TokenStream;
use quote::{ToTokens, quote};

use super::headers::list_items;
use crate::generator::{
  ast::{FieldDef, ParameterLocation, RustPrimitive, StructDef, StructKind},
  converter::GenerationTarget,
};

/// Converts a cookie parameter struct to and from the `Cookie` header.
///
/// Cookie parameters use OpenAPI's `form` style: an array's items are joined with `,`.
/// The client renders the struct into a `Cookie` header of `name=value` pairs, each
/// percent-encoded by the `cookie` crate's `Cookie::encoded`. The server parses the
/// request's `Cookie` header back into it with `Cookie::split_parse_encoded`, rejecting a
/// missing required cookie or a value that doesn't parse. An array of strings keeps each
/// item's text; other arrays ignore empty items and the whitespace around each one.
#[derive(Clone, Copy, Debug)]
pub struct CookieParamsFragment<'a> {
  def: &'a StructDef,
  target: GenerationTarget,
}

impl<'a> CookieParamsFragment<'a> {
  pub fn new(def: &'a StructDef, target: GenerationTarget) -> Self {
    Self { def, target }
  }

  fn render_pairs(self) -> TokenStream {
    let struct_name = &self.def.name;
    let pushes = self.def.fields.iter().filter_map(|field| {
      let name = field.original_name.as_deref()?;
      let ident = &field.name;
      let rendered = render_value(field);
      let push = quote! {
        names.push(#name);
        pairs.push(reqwest_cookie_store::RawCookie::new(#name, #rendered).encoded().to_string());
      };
      Some(if field.rust_type.nullable {
        quote! {
          if let Some(value) = &self.#ident {
            #push
          }
        }
      } else {
        quote! {
          let value = &self.#ident;
          #push
        }
      })
    });

    quote! {
      impl #struct_name {
        /// The `Cookie` header these cookies send, percent-encoded, followed by each of `stored`
        /// whose name none of these cookies sends. `None` when there is nothing to send.
        #[must_use]
        pub fn cookie_header<'a>(&self, stored: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<String> {
          let mut names = vec![];
          let mut pairs = vec![];
          #(#pushes)*
          pairs.extend(
            stored
              .into_iter()
              .filter(|(name, _)| !names.contains(name))
              .map(|(name, value)| format!("{name}={value}")),
          );
          (!pairs.is_empty()).then(|| pairs.join("; "))
        }
      }
    }
  }

  fn parse_header(self) -> TokenStream {
    let struct_name = &self.def.name;
    let fields = self.def.fields.iter().filter_map(|field| {
      let name = field.original_name.as_deref()?;
      let ident = &field.name;
      let invalid_message = format!("invalid value for cookie `{name}`");
      let missing_message = format!("missing required cookie `{name}`");
      let invalid = quote! { anyhow::anyhow!(#invalid_message) };
      let parsed = if !field.rust_type.is_array {
        quote! { value.parse() }
      } else if field.rust_type.base_type == RustPrimitive::String {
        quote! {
          if value.is_empty() {
            Ok(Default::default())
          } else {
            value.split(',').map(|item| item.parse()).collect::<Result<_, _>>()
          }
        }
      } else {
        let items = list_items();
        quote! { #items.map(|item| item.parse()).collect::<Result<_, _>>() }
      };
      Some(if field.rust_type.nullable {
        quote! {
          #ident: cookie(#name)
            .map(|value| #parsed)
            .transpose()
            .map_err(|_| #invalid)?,
        }
      } else {
        quote! {
          #ident: cookie(#name)
            .ok_or_else(|| anyhow::anyhow!(#missing_message))
            .and_then(|value| #parsed.map_err(|_| #invalid))?,
        }
      })
    });

    let cookie_lookup = request_cookie_lookup(&quote! { headers });

    quote! {
      impl core::convert::TryFrom<&http::HeaderMap> for #struct_name {
        type Error = anyhow::Error;

        fn try_from(headers: &http::HeaderMap) -> anyhow::Result<Self> {
          #cookie_lookup
          Ok(Self {
            #(#fields)*
          })
        }
      }
    }
  }
}

impl ToTokens for CookieParamsFragment<'_> {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    if self.def.kind != StructKind::CookieParams || self.def.fields.is_empty() {
      return;
    }
    tokens.extend(match self.target {
      GenerationTarget::Client => self.render_pairs(),
      GenerationTarget::Server => self.parse_header(),
    });
  }
}

/// Binds `cookie`, which finds the percent-decoded value of the request cookie with a given
/// name, from the `Cookie` headers in the `http::HeaderMap` `headers` evaluates to. A cookie
/// that isn't valid percent-encoded UTF-8 is dropped, so it counts as missing.
pub fn request_cookie_lookup(headers: &TokenStream) -> TokenStream {
  quote! {
    let cookies = #headers
      .get_all(http::header::COOKIE)
      .iter()
      .filter_map(|value| value.to_str().ok())
      .flat_map(axum_extra::extract::cookie::Cookie::split_parse_encoded)
      .filter_map(Result::ok)
      .collect::<Vec<_>>();
    let cookie = |name: &str| {
      cookies
        .iter()
        .find(|cookie| cookie.name() == name)
        .map(axum_extra::extract::cookie::Cookie::value_trimmed)
    };
  }
}

/// The text of one cookie value bound as `value`, before encoding.
fn render_value(field: &FieldDef) -> TokenStream {
  if field.rust_type.is_array {
    quote! { value.iter().map(ToString::to_string).collect::<Vec<_>>().join(",") }
  } else if field.rust_type.base_type == RustPrimitive::String {
    quote! { value }
  } else {
    quote! { value.to_string() }
  }
}

/// Builds the `Cookie` header an operation's cookie parameters send, as `cookie_header`.
///
/// A request that carries its own `Cookie` header keeps `reqwest` from adding the
/// client's cookie store, so the stored cookies for the URL are merged in after the
/// parameters, leaving out any whose name a parameter sends.
#[derive(Clone, Copy, Debug)]
pub struct CookieHeaderFragment {
  has_cookie_store: bool,
}

impl CookieHeaderFragment {
  /// The fragment for an operation that sends cookie parameters, or `None` when it sends none.
  pub fn new(parameters: &[FieldDef], has_cookie_store: bool) -> Option<Self> {
    parameters
      .iter()
      .any(|parameter| parameter.parameter_location == Some(ParameterLocation::Cookie))
      .then_some(Self { has_cookie_store })
  }

  /// Attaches `cookie_header` to `req_builder`.
  pub fn attach() -> TokenStream {
    quote! {
      if let Some(cookie) = cookie_header {
        req_builder = req_builder.header(reqwest::header::COOKIE, cookie);
      }
    }
  }
}

impl ToTokens for CookieHeaderFragment {
  fn to_tokens(&self, tokens: &mut TokenStream) {
    let header = if self.has_cookie_store {
      quote! {
        let cookie_header = {
          let store = self.cookies.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
          request.cookie.cookie_header(store.get_request_values(&url))
        };
      }
    } else {
      quote! {
        let cookie_header = request.cookie.cookie_header(std::iter::empty::<(&str, &str)>());
      }
    };
    tokens.extend(header);
  }
}

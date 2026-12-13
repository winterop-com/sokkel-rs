//! The derive macro for [`sokkel-settings`](https://docs.rs/sokkel-settings).
//!
//! Use it through that crate, which re-exports it as `Settings` and
//! documents every attribute with an example; depending on this crate
//! alone gives a macro whose generated code has nothing to call.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! /// Settings for the service.
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     /// The port to listen on.
//!     #[setting(default = 8080)]
//!     port: u16,
//! }
//!
//! let config = Config::builder().env_vars([("APP_PORT", "9000")]).load()?;
//! assert_eq!(config.port, 9000);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```

#![warn(missing_docs)]

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{ToTokens, quote};
use syn::{
    Attribute, Data, DeriveInput, Expr, Fields, LitStr, Path, Type, parse_macro_input,
    spanned::Spanned,
};

/// Derives `sokkel_settings::Settings` for a struct with named fields that
/// also derives serde's `Deserialize`.
///
/// On the struct, `#[settings(...)]` takes `env_prefix`, `nested_delimiter`,
/// `config_env`, `config_file`, `dotenv` and `validate`; on a field,
/// `#[setting(...)]` takes `default`, `default = expr`, `env`, `alias`,
/// `nested` and `secret`. The `sokkel-settings` crate documents each with an
/// example.
///
/// ```
/// use sokkel_settings::{Settings, Violations};
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_", validate = check)]
/// struct Config {
///     #[setting(default = 8080, alias = "PORT")]
///     port: u16,
///     #[setting(nested)]
///     database: Database,
/// }
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// struct Database {
///     #[setting(env = "DATABASE_URL")]
///     url: String,
/// }
///
/// fn check(config: &Config) -> Result<(), Violations> {
///     let mut v = Violations::new();
///     v.check(config.port != 0, "port", "must not be 0");
///     v.into_result()
/// }
///
/// let config = Config::builder()
///     .env_vars([("PORT", "9000"), ("DATABASE_URL", "postgres://db")])
///     .load()?;
/// assert_eq!((config.port, config.database.url.as_str()), (9000, "postgres://db"));
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
#[proc_macro_derive(Settings, attributes(settings, setting))]
pub fn derive_settings(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// What `#[settings(...)]` on the struct says.
#[derive(Default)]
struct StructAttrs {
    env_prefix: Option<String>,
    nested_delimiter: Option<String>,
    config_env: Option<String>,
    config_file: Option<String>,
    dotenv: Option<String>,
    validate: Option<Path>,
}

/// What `#[serde(...)]` on the struct says that matters here.
#[derive(Default)]
struct SerdeStruct {
    rename_all: Option<String>,
    default: bool,
}

/// What `#[setting(...)]` on a field says.
#[derive(Default)]
struct FieldAttrs {
    default: Option<Option<Expr>>,
    env: Option<String>,
    aliases: Vec<String>,
    nested: bool,
    secret: bool,
}

/// What `#[serde(...)]` on a field says that matters here.
#[derive(Default)]
struct SerdeField {
    rename: Option<String>,
    default: bool,
    skip: bool,
    flatten: Option<Span>,
    /// `deserialize_with` or `with`: the field's type alone does not say
    /// how it deserializes.
    custom: bool,
}

/// Replaces every `Self` in `tokens` with `name`.
fn replace_self(tokens: TokenStream2, name: &syn::Ident) -> TokenStream2 {
    tokens
        .into_iter()
        .map(|tree| match tree {
            proc_macro2::TokenTree::Ident(ident) if ident == "Self" => {
                proc_macro2::TokenTree::Ident(syn::Ident::new(&name.to_string(), ident.span()))
            }
            proc_macro2::TokenTree::Group(group) => {
                let mut replaced =
                    proc_macro2::Group::new(group.delimiter(), replace_self(group.stream(), name));
                replaced.set_span(group.span());
                proc_macro2::TokenTree::Group(replaced)
            }
            other => other,
        })
        .collect()
}

fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            input.generics.span(),
            "Settings cannot be derived for a generic struct",
        ));
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.ident.span(),
            "Settings can be derived only for a struct",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(
            input.ident.span(),
            "Settings needs a struct with named fields",
        ));
    };

    let attrs = struct_attrs(&input.attrs)?;
    let serde = serde_struct(&input.attrs);

    let mut schema_fields = Vec::new();
    let mut checks = Vec::new();
    let mut nested_validation = Vec::new();
    for field in &fields.named {
        let Some(ident) = &field.ident else {
            continue;
        };
        let serde_field = serde_field(&field.attrs);
        if serde_field.skip {
            continue;
        }
        if let Some(span) = serde_field.flatten {
            return Err(syn::Error::new(
                span,
                "#[serde(flatten)] is not supported by Settings; use #[setting(nested)]",
            ));
        }
        let setting = field_attrs(&field.attrs)?;
        let ident_name = ident.to_string();
        let ident_name = ident_name.trim_start_matches("r#");
        let key = serde_field.rename.clone().unwrap_or_else(|| {
            serde
                .rename_all
                .as_deref()
                .map_or_else(|| ident_name.to_owned(), |rule| rename(ident_name, rule))
        });
        let ty = &field.ty;
        let doc = doc(&field.attrs);
        let ty_text = type_text(ty);

        let mut built = quote! {
            ::sokkel_settings::Field::__new(#key, #doc, #ty_text)
        };
        if let Some(env) = &setting.env {
            built = quote! { #built.__env(#env) };
        }
        if !setting.aliases.is_empty() {
            let aliases = &setting.aliases;
            built = quote! { #built.__aliases(&[#(#aliases),*]) };
        }
        let secret = setting.secret || mentions(ty, "Secret");
        if secret {
            built = quote! { #built.__secret() };
        } else {
            // The spelling may hide a Secret behind an alias: ask the
            // compiler, which knows the type.
            built = quote! {
                #built.__secret_probe(|| {
                    #[allow(unused_imports)]
                    use ::sokkel_settings::__private::{NotSecretByType as _, SecretByType as _};
                    (&&::sokkel_settings::__private::SecretProbe::<#ty>::new()).is_secret()
                })
            };
        }
        let optional = outer_is(ty, "Option");
        if optional {
            built = quote! { #built.__optional() };
        }
        let serde_default = serde_field.default || serde.default;
        if serde_default {
            built = quote! { #built.__serde_default() };
        }

        if setting.nested {
            if setting.default.is_some() || setting.env.is_some() || !setting.aliases.is_empty() {
                return Err(syn::Error::new(
                    field.span(),
                    "a nested field takes its defaults and variables from its own fields",
                ));
            }
            built = quote! {
                #built.__nested(<#ty as ::sokkel_settings::Settings>::schema)
            };
            // An absent struct that serde fills with its default has
            // nothing to check.
            checks.push(quote! {
                path.push(#key);
                if !#serde_default || checker.present(&path) {
                    <#ty as ::sokkel_settings::Settings>::__check(checker, &path);
                }
                path.pop();
            });
            nested_validation.push(quote! {
                if let ::core::result::Result::Err(found) =
                    ::sokkel_settings::Settings::validate(&self.#ident)
                {
                    violations.extend_nested(#key, found);
                }
            });
        } else {
            if let Some(default) = &setting.default {
                let value = match default {
                    // The default lives in a static, outside the impl, where
                    // `Self` means nothing: name the type instead.
                    Some(expr) => replace_self(expr.to_token_stream(), name),
                    None => quote! { ::core::default::Default::default() },
                };
                built = quote! {
                    #built.__default(|| {
                        let value: #ty = #value;
                        ::sokkel_settings::__private::ToValue::to_value(&value)
                    })
                };
            }
            // A field with its own deserializer is left to the whole
            // struct's deserialization; checking its type alone would be wrong.
            if !serde_field.custom {
                let may_be_absent = setting.default.is_some() || serde_default;
                checks.push(quote! {
                    path.push(#key);
                    checker.field::<#ty>(&path, #may_be_absent);
                    path.pop();
                });
            }
        }
        schema_fields.push(built);
    }

    let struct_name = name.to_string();
    let struct_doc = doc(&input.attrs);
    let env_prefix = attrs.env_prefix.unwrap_or_default();
    let delimiter = attrs.nested_delimiter.unwrap_or_else(|| "__".to_owned());
    let option = |value: Option<String>| match value {
        Some(v) => quote! { ::core::option::Option::Some(#v) },
        None => quote! { ::core::option::Option::None },
    };
    let config_env = option(attrs.config_env);
    let config_file = option(attrs.config_file);
    let dotenv = option(attrs.dotenv);
    let validator_call = attrs.validate.map(|path| {
        quote! {
            if let ::core::result::Result::Err(found) = #path(self) {
                violations.extend(found);
            }
        }
    });

    Ok(quote! {
        #[automatically_derived]
        impl ::sokkel_settings::Settings for #name {
            fn schema() -> &'static ::sokkel_settings::Schema {
                static SCHEMA: ::sokkel_settings::Schema = ::sokkel_settings::Schema::__new(
                    #struct_name,
                    #struct_doc,
                    #env_prefix,
                    #delimiter,
                    #config_env,
                    #config_file,
                    #dotenv,
                    &[#(#schema_fields),*],
                );
                &SCHEMA
            }

            fn validate(&self) -> ::core::result::Result<(), ::sokkel_settings::Violations> {
                #[allow(unused_mut)]
                let mut violations = ::sokkel_settings::Violations::new();
                #(#nested_validation)*
                #validator_call
                violations.into_result()
            }

            fn __check(
                checker: &mut ::sokkel_settings::__private::Checker<'_>,
                prefix: &[&'static str],
            ) {
                #[allow(unused_mut)]
                let mut path: ::std::vec::Vec<&'static str> = prefix.to_vec();
                #(#checks)*
            }
        }
    })
}

fn struct_attrs(attrs: &[Attribute]) -> syn::Result<StructAttrs> {
    let mut out = StructAttrs::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("settings")) {
        attr.parse_nested_meta(|meta| {
            let string = |meta: &syn::meta::ParseNestedMeta| -> syn::Result<String> {
                Ok(meta.value()?.parse::<LitStr>()?.value())
            };
            if meta.path.is_ident("env_prefix") {
                out.env_prefix = Some(string(&meta)?);
            } else if meta.path.is_ident("nested_delimiter") {
                let delimiter = string(&meta)?;
                if delimiter.is_empty() {
                    return Err(meta.error("the nested delimiter cannot be empty"));
                }
                out.nested_delimiter = Some(delimiter);
            } else if meta.path.is_ident("config_env") {
                out.config_env = Some(string(&meta)?);
            } else if meta.path.is_ident("config_file") {
                out.config_file = Some(string(&meta)?);
            } else if meta.path.is_ident("dotenv") {
                out.dotenv = Some(string(&meta)?);
            } else if meta.path.is_ident("validate") {
                out.validate = Some(meta.value()?.parse::<Path>()?);
            } else {
                return Err(meta.error(
                    "expected env_prefix, nested_delimiter, config_env, config_file, \
                     dotenv or validate",
                ));
            }
            Ok(())
        })?;
    }
    Ok(out)
}

fn field_attrs(attrs: &[Attribute]) -> syn::Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("setting")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("default") {
                out.default = Some(if meta.input.peek(syn::Token![=]) {
                    Some(meta.value()?.parse::<Expr>()?)
                } else {
                    None
                });
            } else if meta.path.is_ident("env") {
                out.env = Some(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("alias") {
                out.aliases.push(meta.value()?.parse::<LitStr>()?.value());
            } else if meta.path.is_ident("nested") {
                out.nested = true;
            } else if meta.path.is_ident("secret") {
                out.secret = true;
            } else {
                return Err(meta.error("expected default, env, alias, nested or secret"));
            }
            Ok(())
        })?;
    }
    Ok(out)
}

/// Skips the value of a serde attribute this macro does not care about.
fn skip_value(meta: &syn::meta::ParseNestedMeta) -> syn::Result<()> {
    if meta.input.peek(syn::Token![=]) {
        meta.value()?.parse::<Expr>()?;
    } else if meta.input.peek(syn::token::Paren) {
        meta.parse_nested_meta(|inner| skip_value(&inner))?;
    }
    Ok(())
}

/// Reads serde's struct attributes. Errors are left to serde to report.
fn serde_struct(attrs: &[Attribute]) -> SerdeStruct {
    let mut out = SerdeStruct::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename_all") {
                if meta.input.peek(syn::Token![=]) {
                    out.rename_all = Some(meta.value()?.parse::<LitStr>()?.value());
                } else {
                    // rename_all(deserialize = "...", serialize = "...")
                    meta.parse_nested_meta(|inner| {
                        if inner.path.is_ident("deserialize") {
                            out.rename_all = Some(inner.value()?.parse::<LitStr>()?.value());
                        } else {
                            skip_value(&inner)?;
                        }
                        Ok(())
                    })?;
                }
            } else if meta.path.is_ident("default") {
                out.default = true;
                skip_value(&meta)?;
            } else {
                skip_value(&meta)?;
            }
            Ok(())
        });
    }
    out
}

/// Reads serde's field attributes. Errors are left to serde to report.
fn serde_field(attrs: &[Attribute]) -> SerdeField {
    let mut out = SerdeField::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                if meta.input.peek(syn::Token![=]) {
                    out.rename = Some(meta.value()?.parse::<LitStr>()?.value());
                } else {
                    meta.parse_nested_meta(|inner| {
                        if inner.path.is_ident("deserialize") {
                            out.rename = Some(inner.value()?.parse::<LitStr>()?.value());
                        } else {
                            skip_value(&inner)?;
                        }
                        Ok(())
                    })?;
                }
            } else if meta.path.is_ident("default") {
                out.default = true;
                skip_value(&meta)?;
            } else if meta.path.is_ident("skip") || meta.path.is_ident("skip_deserializing") {
                out.skip = true;
            } else if meta.path.is_ident("flatten") {
                out.flatten = Some(meta.path.span());
            } else if meta.path.is_ident("deserialize_with") || meta.path.is_ident("with") {
                out.custom = true;
                skip_value(&meta)?;
            } else {
                skip_value(&meta)?;
            }
            Ok(())
        });
    }
    out
}

/// Joins `///` comments, dropping the one space after `///`.
fn doc(attrs: &[Attribute]) -> String {
    let mut lines = Vec::new();
    for attr in attrs.iter().filter(|a| a.path().is_ident("doc")) {
        if let syn::Meta::NameValue(nv) = &attr.meta
            && let Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) = &nv.value
        {
            for line in text.value().split('\n') {
                lines.push(line.strip_prefix(' ').unwrap_or(line).trim_end().to_owned());
            }
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    while lines.first().is_some_and(String::is_empty) {
        lines.remove(0);
    }
    lines.join("\n")
}

/// The type as written, with tokens' spaces removed: `Option<Secret<String>>`.
fn type_text(ty: &Type) -> String {
    let raw = ty.to_token_stream().to_string();
    let mut out = String::with_capacity(raw.len());
    for part in raw.split(' ') {
        if part == "," {
            out.push_str(", ");
        } else {
            out.push_str(part);
        }
    }
    out
}

/// Whether the outermost type's last path segment is `name`.
fn outer_is(ty: &Type, name: &str) -> bool {
    match ty {
        Type::Path(path) => path
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name),
        Type::Group(group) => outer_is(&group.elem, name),
        Type::Paren(paren) => outer_is(&paren.elem, name),
        _ => false,
    }
}

/// Whether `name` appears anywhere in the type.
fn mentions(ty: &Type, name: &str) -> bool {
    fn walk(tokens: TokenStream2, name: &str) -> bool {
        tokens.into_iter().any(|token| match token {
            proc_macro2::TokenTree::Ident(ident) => ident == name,
            proc_macro2::TokenTree::Group(group) => walk(group.stream(), name),
            _ => false,
        })
    }
    walk(ty.to_token_stream(), name)
}

/// Applies a serde `rename_all` rule to a snake_case field name.
/// Renames a field the way serde's `rename_all` does, which takes field
/// names to be snake case already: `lowercase` leaves them alone.
fn rename(field: &str, rule: &str) -> String {
    let pascal = || {
        let mut out = String::new();
        let mut capitalize = true;
        for ch in field.chars() {
            if ch == '_' {
                capitalize = true;
            } else if capitalize {
                out.push(ch.to_ascii_uppercase());
                capitalize = false;
            } else {
                out.push(ch);
            }
        }
        out
    };
    match rule {
        "UPPERCASE" | "SCREAMING_SNAKE_CASE" => field.to_ascii_uppercase(),
        "PascalCase" => pascal(),
        "camelCase" => {
            let pascal = pascal();
            let mut chars = pascal.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_ascii_lowercase().to_string() + chars.as_str()
            })
        }
        "kebab-case" => field.replace('_', "-"),
        "SCREAMING-KEBAB-CASE" => field.to_ascii_uppercase().replace('_', "-"),
        // lowercase, snake_case and anything serde would refuse anyway.
        _ => field.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::rename;

    #[test]
    fn renames_like_serde() {
        assert_eq!(rename("pool_size", "camelCase"), "poolSize");
        assert_eq!(rename("pool_size", "PascalCase"), "PoolSize");
        assert_eq!(rename("pool_size", "kebab-case"), "pool-size");
        assert_eq!(rename("pool_size", "SCREAMING_SNAKE_CASE"), "POOL_SIZE");
        assert_eq!(rename("pool_size", "SCREAMING-KEBAB-CASE"), "POOL-SIZE");
        assert_eq!(rename("pool_size", "UPPERCASE"), "POOL_SIZE");
        assert_eq!(rename("pool_size", "snake_case"), "pool_size");
        assert_eq!(rename("myURL", "lowercase"), "myURL");
        assert_eq!(rename("myURL", "UPPERCASE"), "MYURL");
        assert_eq!(rename("my_url", "camelCase"), "myUrl");
        assert_eq!(rename("myURL_x", "PascalCase"), "MyURLX");
    }
}

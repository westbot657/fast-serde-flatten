use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{
    meta::ParseNestedMeta, parse_macro_input, parse_quote, Attribute, Data, DeriveInput, Error,
    Fields, LitStr, Path, Token, Type,
};

enum DefaultKind {
    Trait,
    Path(Path),
}

#[derive(Default)]
struct ContainerAttrs {
    rename_all: Option<String>,
    deny_unknown: bool,
    default: Option<DefaultKind>,
}

#[derive(Default)]
struct FieldAttrs {
    rename: Option<String>,
    aliases: Vec<String>,
    flatten: bool,
    default: Option<DefaultKind>,
    deserialize_fn: Option<Path>,
    skip: bool,
}

struct Field {
    ident: syn::Ident,
    ty: Type,
    attrs: FieldAttrs,
    names: Vec<String>,
}

fn read_de_name(meta: ParseNestedMeta) -> syn::Result<Option<String>> {
    if meta.input.peek(Token![=]) {
        Ok(Some(meta.value()?.parse::<LitStr>()?.value()))
    } else {
        let mut out = None;
        meta.parse_nested_meta(|m| {
            let v = m.value()?.parse::<LitStr>()?.value();
            if m.path.is_ident("deserialize") {
                out = Some(v);
            }
            Ok(())
        })?;
        Ok(out)
    }
}

fn read_default(meta: ParseNestedMeta) -> syn::Result<DefaultKind> {
    if meta.input.peek(Token![=]) {
        let s: LitStr = meta.value()?.parse()?;
        Ok(DefaultKind::Path(s.parse()?))
    } else {
        Ok(DefaultKind::Trait)
    }
}

fn skip_value(meta: ParseNestedMeta) -> syn::Result<()> {
    let _: LitStr = meta.value()?.parse()?;
    Ok(())
}

fn parse_container(attrs: &[Attribute]) -> syn::Result<ContainerAttrs> {
    let mut a = ContainerAttrs::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            let name = meta.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match name.as_str() {
                "rename_all" => a.rename_all = read_de_name(meta)?,
                "deny_unknown_fields" => a.deny_unknown = true,
                "default" => a.default = Some(read_default(meta)?),
                "rename" => {
                    read_de_name(meta)?;
                }
                _ => return Err(meta.error(format!("`{name}` is not supported by FastDeserialize"))),
            }
            Ok(())
        })?;
    }
    Ok(a)
}

fn parse_field(attrs: &[Attribute]) -> syn::Result<FieldAttrs> {
    let mut a = FieldAttrs::default();
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            let name = meta.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
            match name.as_str() {
                "rename" => a.rename = read_de_name(meta)?,
                "alias" => a.aliases.push(meta.value()?.parse::<LitStr>()?.value()),
                "flatten" => a.flatten = true,
                "default" => a.default = Some(read_default(meta)?),
                "skip" | "skip_deserializing" => a.skip = true,
                "with" => {
                    let p: Path = meta.value()?.parse::<LitStr>()?.parse()?;
                    a.deserialize_fn = Some(parse_quote!(#p::deserialize));
                }
                "deserialize_with" => {
                    a.deserialize_fn = Some(meta.value()?.parse::<LitStr>()?.parse()?);
                }
                // serialization-only attributes, irrelevant here
                "skip_serializing" => {}
                "serialize_with" | "skip_serializing_if" => skip_value(meta)?,
                _ => return Err(meta.error(format!("`{name}` is not supported by FastDeserialize"))),
            }
            Ok(())
        })?;
    }
    Ok(a)
}

fn apply_case(rule: Option<&str>, s: &str) -> syn::Result<String> {
    let pascal = || {
        s.split('_')
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    None => String::new(),
                }
            })
            .collect::<String>()
    };
    Ok(match rule {
        None | Some("snake_case") => s.to_string(),
        Some("lowercase") => s.to_lowercase(),
        Some("UPPERCASE") | Some("SCREAMING_SNAKE_CASE") => s.to_uppercase(),
        Some("PascalCase") => pascal(),
        Some("camelCase") => {
            let p = pascal();
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
                None => p,
            }
        }
        Some("kebab-case") => s.replace('_', "-"),
        Some("SCREAMING-KEBAB-CASE") => s.to_uppercase().replace('_', "-"),
        Some(other) => {
            return Err(Error::new(proc_macro2::Span::call_site(), format!("unknown rename_all rule `{other}`")))
        }
    })
}

#[proc_macro_derive(FastDeserialize, attributes(serde))]
pub fn derive_fast_deserialize(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(input).unwrap_or_else(|e| e.to_compile_error()).into()
}

fn expand(input: DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(&input.generics, "FastDeserialize does not support generic structs"));
    }
    let Data::Struct(data) = &input.data else {
        return Err(Error::new_spanned(name, "FastDeserialize only supports structs with named fields"));
    };
    let Fields::Named(named) = &data.fields else {
        return Err(Error::new_spanned(name, "FastDeserialize only supports structs with named fields"));
    };

    let c = parse_container(&input.attrs)?;

    let mut fields = Vec::new();
    for f in &named.named {
        let ident = f.ident.clone().unwrap();
        let attrs = parse_field(&f.attrs)?;
        let raw = ident.to_string();
        let raw = raw.strip_prefix("r#").unwrap_or(&raw);
        let primary = match &attrs.rename {
            Some(r) => r.clone(),
            None => apply_case(c.rename_all.as_deref(), raw)?,
        };
        let mut names = vec![primary];
        names.extend(attrs.aliases.iter().cloned());
        fields.push(Field { ident, ty: f.ty.clone(), attrs, names });
    }

    let builder = format_ident!("__{}FlatBuilder", name);
    let name_str = name.to_string();

    let mut builder_fields = Vec::new();
    let mut arms = Vec::new();
    let mut flat_tries = Vec::new();
    let mut inits = Vec::new();
    let mut own_names: Vec<String> = Vec::new();

    for Field { ident, ty, attrs: a, names } in &fields {
        if a.flatten {
            builder_fields.push(quote!(#ident: <#ty as ::fast_serde_flatten::FlatDeserialize>::Builder));
            flat_tries.push(quote! {
                if ::fast_serde_flatten::FlatBuilder::try_key(&mut self.#ident, key, &mut *map)? {
                    return ::core::result::Result::Ok(true);
                }
            });
            inits.push(quote!(#ident: ::fast_serde_flatten::FlatBuilder::finish::<__E>(self.#ident)?));
            continue;
        }

        let primary = &names[0];
        let missing_default: Option<TokenStream2> = match &a.default {
            Some(DefaultKind::Trait) => Some(quote!(::core::default::Default::default())),
            Some(DefaultKind::Path(p)) => Some(quote!(#p())),
            None if c.default.is_some() => Some(quote!(__d.#ident)),
            None => None,
        };

        if a.skip {
            let e = missing_default.unwrap_or_else(|| quote!(::core::default::Default::default()));
            inits.push(quote!(#ident: #e));
            continue;
        }

        builder_fields.push(quote!(#ident: ::core::option::Option<#ty>));
        own_names.extend(names.iter().cloned());

        let read = match &a.deserialize_fn {
            None => quote!(map.next_value::<#ty>()?),
            Some(path) => quote!({
                struct __W(#ty);
                impl<'de> ::fast_serde_flatten::serde::Deserialize<'de> for __W {
                    fn deserialize<__D: ::fast_serde_flatten::serde::Deserializer<'de>>(
                        d: __D,
                    ) -> ::core::result::Result<Self, __D::Error> {
                        #path(d).map(__W)
                    }
                }
                map.next_value::<__W>()?.0
            }),
        };
        arms.push(quote! {
            #(#names)|* => {
                if self.#ident.is_some() {
                    return ::core::result::Result::Err(
                        <A::Error as ::fast_serde_flatten::serde::de::Error>::duplicate_field(#primary)
                    );
                }
                self.#ident = ::core::option::Option::Some(#read);
                return ::core::result::Result::Ok(true);
            }
        });

        let missing = missing_default
            .unwrap_or_else(|| quote!(::fast_serde_flatten::missing_field::<#ty, __E>(#primary)?));
        inits.push(quote!(#ident: match self.#ident {
            ::core::option::Option::Some(v) => v,
            ::core::option::Option::None => #missing,
        }));
    }

    let default_decl = match &c.default {
        Some(DefaultKind::Trait) => quote!(let __d: #name = ::core::default::Default::default();),
        Some(DefaultKind::Path(p)) => quote!(let __d: #name = #p();),
        None => quote!(),
    };

    let deny = if c.deny_unknown {
        quote!(::core::option::Option::Some(&[#(#own_names),*]))
    } else {
        quote!(::core::option::Option::None)
    };

    Ok(quote! {
        #[doc(hidden)]
        #[allow(non_camel_case_types, dead_code)]
        #[derive(Default)]
        pub struct #builder {
            #(#builder_fields,)*
        }

        impl ::fast_serde_flatten::FlatBuilder for #builder {
            type Output = #name;

            fn try_key<'de, A: ::fast_serde_flatten::serde::de::MapAccess<'de>>(
                &mut self,
                key: &str,
                map: &mut A,
            ) -> ::core::result::Result<bool, A::Error> {
                match key {
                    #(#arms)*
                    _ => {}
                }
                #(#flat_tries)*
                ::core::result::Result::Ok(false)
            }

            #[allow(unused_variables)]
            fn finish<__E: ::fast_serde_flatten::serde::de::Error>(
                self,
            ) -> ::core::result::Result<#name, __E> {
                #default_decl
                ::core::result::Result::Ok(#name { #(#inits,)* })
            }
        }

        impl ::fast_serde_flatten::FlatDeserialize for #name {
            type Builder = #builder;
        }

        impl<'de> ::fast_serde_flatten::serde::Deserialize<'de> for #name {
            fn deserialize<__D: ::fast_serde_flatten::serde::Deserializer<'de>>(
                d: __D,
            ) -> ::core::result::Result<Self, __D::Error> {
                ::fast_serde_flatten::deserialize_struct(d, #name_str, #deny)
            }
        }
    })
}
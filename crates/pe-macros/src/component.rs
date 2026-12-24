use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    Attribute, Data, DeriveInput, Expr, Fields, GenericArgument, Lit, Meta, PathArguments, Type,
};

#[derive(Default)]
struct StructPeAttrs {
    name: Option<String>,
    summary: Option<String>,
}

#[derive(Default)]
struct FieldPeAttrs {
    name: Option<String>,
    description: Option<String>,
    min: Option<BoundNumber>,
    max: Option<BoundNumber>,
    /// A function that returns the schema, for a type that this macro cannot read.
    schema: Option<syn::Path>,
    skip: bool,
}

#[derive(Clone, Copy)]
enum BoundNumber {
    Int(i128),
    Float(f64),
}

impl BoundNumber {
    fn as_f64(self) -> f64 {
        match self {
            Self::Int(v) => v as f64,
            Self::Float(v) => v,
        }
    }

    fn is_greater_than(self, other: Self) -> bool {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a > b,
            _ => self.as_f64() > other.as_f64(),
        }
    }

    fn to_json_value_tokens(self) -> TokenStream {
        match self {
            Self::Int(v) => {
                if let Ok(u) = u64::try_from(v) {
                    quote!(::serde_json::Value::from(#u))
                } else if let Ok(i) = i64::try_from(v) {
                    quote!(::serde_json::Value::from(#i))
                } else {
                    let f = v as f64;
                    quote!(::serde_json::Value::from(#f))
                }
            }
            Self::Float(v) => {
                let normalized = if v == 0.0 { 0.0 } else { v };
                quote!(::serde_json::Value::from(#normalized))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum RenameRule {
    Lower,
    Upper,
    Pascal,
    Camel,
    Snake,
    ScreamingSnake,
    Kebab,
    ScreamingKebab,
}

impl RenameRule {
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "lowercase" => Some(Self::Lower),
            "UPPERCASE" => Some(Self::Upper),
            "PascalCase" => Some(Self::Pascal),
            "camelCase" => Some(Self::Camel),
            "snake_case" => Some(Self::Snake),
            "SCREAMING_SNAKE_CASE" => Some(Self::ScreamingSnake),
            "kebab-case" => Some(Self::Kebab),
            "SCREAMING-KEBAB-CASE" => Some(Self::ScreamingKebab),
            _ => None,
        }
    }

    fn apply(self, ident: &str) -> String {
        match self {
            Self::Lower => ident.to_ascii_lowercase(),
            Self::Upper => ident.to_ascii_uppercase(),
            Self::Pascal => to_pascal_case(ident),
            Self::Camel => {
                let pascal = to_pascal_case(ident);
                let mut chars = pascal.chars();
                match chars.next() {
                    None => String::new(),
                    Some(first) => {
                        let mut out = String::with_capacity(pascal.len());
                        out.push(first.to_ascii_lowercase());
                        out.push_str(chars.as_str());
                        out
                    }
                }
            }
            Self::Snake => ident.to_string(),
            Self::ScreamingSnake => ident.to_ascii_uppercase(),
            Self::Kebab => ident.replace('_', "-"),
            Self::ScreamingKebab => ident.to_ascii_uppercase().replace('_', "-"),
        }
    }
}

fn to_pascal_case(ident: &str) -> String {
    let mut pascal = String::with_capacity(ident.len());
    let mut capitalize = true;
    for ch in ident.chars() {
        if ch == '_' {
            capitalize = true;
        } else if capitalize {
            pascal.push(ch.to_ascii_uppercase());
            capitalize = false;
        } else {
            pascal.push(ch);
        }
    }
    pascal
}

#[derive(Default)]
struct SerdeFieldAttrs {
    rename: Option<String>,
    skip: bool,
    skip_serializing: bool,
    skip_deserializing: bool,
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let data_struct = match &input.data {
        Data::Struct(s) => s,
        _ => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "#[derive(PluginComponent)] can only be derived for structs",
            ));
        }
    };

    let pe_struct = parse_struct_pe_attrs(&input.attrs)?;
    let rename_all = parse_struct_serde_rename_all(&input.attrs)?;
    let struct_doc = extract_doc_comment(&input.attrs);

    let ident = &input.ident;
    let component_name = pe_struct.name.unwrap_or_else(|| ident.to_string());
    let component_summary = pe_struct.summary.unwrap_or(struct_doc);

    let mut prop_inserts = Vec::new();
    let mut required_names = Vec::new();

    match &data_struct.fields {
        Fields::Named(named) => {
            for field in &named.named {
                let field_pe = parse_field_pe_attrs(&field.attrs)?;
                let field_serde = parse_field_serde_attrs(&field.attrs)?;

                if field_pe.skip
                    || field_serde.skip
                    || (field_serde.skip_serializing && field_serde.skip_deserializing)
                {
                    continue;
                }

                let field_ident = field.ident.as_ref().expect("named field has ident");
                let raw_name = field_ident.to_string();
                let clean_name = raw_name.strip_prefix("r#").unwrap_or(&raw_name);

                let json_name = if let Some(n) = field_pe.name {
                    n
                } else if let Some(n) = field_serde.rename {
                    n
                } else if let Some(rule) = rename_all {
                    rule.apply(clean_name)
                } else {
                    clean_name.to_string()
                };

                let field_doc = field_pe
                    .description
                    .unwrap_or_else(|| extract_doc_comment(&field.attrs));
                let description = (!field_doc.is_empty()).then_some(field_doc.as_str());

                let (is_optional, inner_ty) = unwrap_option_type(&field.ty);
                if !is_optional {
                    required_names.push(json_name.clone());
                }

                let bounds = Bounds {
                    min: field_pe.min,
                    max: field_pe.max,
                };
                let prop_schema = match field_pe.schema {
                    Some(schema) => {
                        let desc_insert = push_description_tokens(description);
                        quote! {{
                            let mut __schema: ::serde_json::Value = #schema();
                            if let ::std::option::Option::Some(__m) = __schema.as_object_mut() {
                                #desc_insert
                            }
                            __schema
                        }}
                    }
                    None => schema_for_type(inner_ty, bounds, description),
                };

                prop_inserts.push(quote! {
                    __props.insert(::std::string::String::from(#json_name), #prop_schema);
                });
            }
        }
        Fields::Unit => {}
        Fields::Unnamed(_) => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "#[derive(PluginComponent)] does not support tuple structs; use named fields or a unit struct",
            ));
        }
    }

    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics #ident #ty_generics #where_clause {
            pub const COMPONENT_NAME: &'static str = #component_name;
            pub const COMPONENT_SUMMARY: &'static str = #component_summary;

            pub fn component_schema() -> ::serde_json::Value {
                let mut __props = ::serde_json::Map::new();
                #(#prop_inserts)*

                let __required: ::std::vec::Vec<::serde_json::Value> = ::std::vec![
                    #(::serde_json::Value::from(#required_names)),*
                ];

                let mut __root = ::serde_json::Map::new();
                __root.insert(
                    ::std::string::String::from("type"),
                    ::serde_json::Value::from("object"),
                );
                __root.insert(
                    ::std::string::String::from("title"),
                    ::serde_json::Value::from(Self::COMPONENT_NAME),
                );
                __root.insert(
                    ::std::string::String::from("description"),
                    ::serde_json::Value::from(Self::COMPONENT_SUMMARY),
                );
                __root.insert(
                    ::std::string::String::from("properties"),
                    ::serde_json::Value::Object(__props),
                );
                __root.insert(
                    ::std::string::String::from("required"),
                    ::serde_json::Value::Array(__required),
                );
                ::serde_json::Value::Object(__root)
            }
        }
    })
}

#[derive(Clone, Copy, Default)]
struct Bounds {
    min: Option<BoundNumber>,
    max: Option<BoundNumber>,
}

impl Bounds {
    fn is_empty(self) -> bool {
        self.min.is_none() && self.max.is_none()
    }
}

fn unwrap_parens(mut ty: &Type) -> &Type {
    loop {
        match ty {
            Type::Group(g) => ty = &g.elem,
            Type::Paren(p) => ty = &p.elem,
            _ => return ty,
        }
    }
}

fn unwrap_option_type(ty: &Type) -> (bool, &Type) {
    let mut is_optional = false;
    let mut cur = unwrap_parens(ty);
    while let Some(inner) = extract_option_inner(cur) {
        is_optional = true;
        cur = unwrap_parens(inner);
    }
    (is_optional, cur)
}

fn extract_option_inner(ty: &Type) -> Option<&Type> {
    let Type::Path(tp) = ty else {
        return None;
    };
    if tp.qself.is_some() {
        return None;
    }
    let segs = &tp.path.segments;
    let last = segs.last()?;
    if last.ident != "Option" {
        return None;
    }
    let is_option_path =
        segs.len() == 1 || (segs.len() >= 2 && segs[segs.len() - 2].ident == "option");
    if !is_option_path {
        return None;
    }
    first_type_arg(&last.arguments)
}

fn first_type_arg(args: &PathArguments) -> Option<&Type> {
    let PathArguments::AngleBracketed(ab) = args else {
        return None;
    };
    ab.args.iter().find_map(|arg| match arg {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

fn nth_type_arg(args: &PathArguments, idx: usize) -> Option<&Type> {
    let PathArguments::AngleBracketed(ab) = args else {
        return None;
    };
    ab.args
        .iter()
        .filter_map(|arg| match arg {
            GenericArgument::Type(t) => Some(t),
            _ => None,
        })
        .nth(idx)
}

fn is_numeric_type(ty: &Type) -> bool {
    let ty = unwrap_parens(ty);
    let Type::Path(tp) = ty else {
        return false;
    };
    if tp.qself.is_some() {
        return false;
    }
    let Some(last) = tp.path.segments.last() else {
        return false;
    };
    matches!(
        last.ident.to_string().as_str(),
        "f32"
            | "f64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
    )
}

fn push_bounds_tokens(bounds: Bounds) -> TokenStream {
    let min_insert = bounds.min.map(|b| {
        let val = b.to_json_value_tokens();
        quote! {
            __m.insert(::std::string::String::from("minimum"), #val);
        }
    });
    let max_insert = bounds.max.map(|b| {
        let val = b.to_json_value_tokens();
        quote! {
            __m.insert(::std::string::String::from("maximum"), #val);
        }
    });
    quote! {
        #min_insert
        #max_insert
    }
}

fn push_description_tokens(description: Option<&str>) -> TokenStream {
    description
        .map(|d| {
            quote! {
                __m.insert(::std::string::String::from("description"), ::serde_json::Value::from(#d));
            }
        })
        .unwrap_or_default()
}

fn fixed_array_schema(
    item_kind: &str,
    len: usize,
    bounds: Bounds,
    description: Option<&str>,
) -> TokenStream {
    let item_bounds = if matches!(item_kind, "number" | "integer") {
        push_bounds_tokens(bounds)
    } else {
        TokenStream::new()
    };
    let desc_insert = push_description_tokens(description);
    quote! {{
        let mut __item = ::serde_json::Map::new();
        __item.insert(::std::string::String::from("type"), ::serde_json::Value::from(#item_kind));
        {
            let __m = &mut __item;
            #item_bounds
        }
        let mut __m = ::serde_json::Map::new();
        __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("array"));
        __m.insert(::std::string::String::from("items"), ::serde_json::Value::Object(__item));
        __m.insert(::std::string::String::from("minItems"), ::serde_json::Value::from(#len));
        __m.insert(::std::string::String::from("maxItems"), ::serde_json::Value::from(#len));
        #desc_insert
        ::serde_json::Value::Object(__m)
    }}
}

fn primitive_schema(kind: &str, bounds: Bounds, description: Option<&str>) -> TokenStream {
    let bounds_insert = push_bounds_tokens(bounds);
    let desc_insert = push_description_tokens(description);
    quote! {{
        let mut __m = ::serde_json::Map::new();
        __m.insert(::std::string::String::from("type"), ::serde_json::Value::from(#kind));
        #bounds_insert
        #desc_insert
        ::serde_json::Value::Object(__m)
    }}
}

fn schema_for_type(ty: &Type, bounds: Bounds, description: Option<&str>) -> TokenStream {
    let ty = unwrap_parens(ty);
    match ty {
        Type::Array(arr) => {
            let elem_is_num = is_numeric_type(&arr.elem);
            let item_bounds = if elem_is_num {
                bounds
            } else {
                Bounds::default()
            };
            let item_schema = schema_for_type(&arr.elem, item_bounds, None);
            let len_expr = &arr.len;
            let desc_insert = push_description_tokens(description);
            quote! {{
                let mut __m = ::serde_json::Map::new();
                __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("array"));
                __m.insert(::std::string::String::from("items"), #item_schema);
                let __len: usize = #len_expr;
                __m.insert(::std::string::String::from("minItems"), ::serde_json::Value::from(__len));
                __m.insert(::std::string::String::from("maxItems"), ::serde_json::Value::from(__len));
                #desc_insert
                ::serde_json::Value::Object(__m)
            }}
        }
        Type::Slice(slice) => {
            let elem_is_num = is_numeric_type(&slice.elem);
            let item_bounds = if elem_is_num {
                bounds
            } else {
                Bounds::default()
            };
            let item_schema = schema_for_type(&slice.elem, item_bounds, None);
            let desc_insert = push_description_tokens(description);
            quote! {{
                let mut __m = ::serde_json::Map::new();
                __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("array"));
                __m.insert(::std::string::String::from("items"), #item_schema);
                #desc_insert
                ::serde_json::Value::Object(__m)
            }}
        }
        Type::Reference(r) => schema_for_type(&r.elem, bounds, description),
        Type::Tuple(tup) => {
            if tup.elems.is_empty() {
                primitive_schema("null", Bounds::default(), description)
            } else {
                let len = tup.elems.len();
                let desc_insert = push_description_tokens(description);
                quote! {{
                    let mut __m = ::serde_json::Map::new();
                    __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("array"));
                    __m.insert(::std::string::String::from("minItems"), ::serde_json::Value::from(#len));
                    __m.insert(::std::string::String::from("maxItems"), ::serde_json::Value::from(#len));
                    #desc_insert
                    ::serde_json::Value::Object(__m)
                }}
            }
        }
        Type::Path(tp) if tp.qself.is_none() => {
            let Some(last) = tp.path.segments.last() else {
                return primitive_schema("object", bounds, description);
            };
            let ident_str = last.ident.to_string();
            match ident_str.as_str() {
                "f32" | "f64" => primitive_schema("number", bounds, description),
                "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64"
                | "u128" | "usize" => primitive_schema("integer", bounds, description),
                "bool" => primitive_schema("boolean", Bounds::default(), description),
                "String" | "str" => primitive_schema("string", Bounds::default(), description),
                "char" => {
                    let desc_insert = push_description_tokens(description);
                    quote! {{
                        let mut __m = ::serde_json::Map::new();
                        __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("string"));
                        __m.insert(::std::string::String::from("minLength"), ::serde_json::Value::from(1usize));
                        __m.insert(::std::string::String::from("maxLength"), ::serde_json::Value::from(1usize));
                        #desc_insert
                        ::serde_json::Value::Object(__m)
                    }}
                }
                "Vec" | "VecDeque" => {
                    let item_schema = if let Some(inner) = first_type_arg(&last.arguments) {
                        let item_bounds = if is_numeric_type(inner) {
                            bounds
                        } else {
                            Bounds::default()
                        };
                        schema_for_type(inner, item_bounds, None)
                    } else {
                        quote!(::serde_json::Value::Object(::serde_json::Map::new()))
                    };
                    let desc_insert = push_description_tokens(description);
                    quote! {{
                        let mut __m = ::serde_json::Map::new();
                        __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("array"));
                        __m.insert(::std::string::String::from("items"), #item_schema);
                        #desc_insert
                        ::serde_json::Value::Object(__m)
                    }}
                }
                "BTreeSet" | "HashSet" => {
                    let item_schema = if let Some(inner) = first_type_arg(&last.arguments) {
                        let item_bounds = if is_numeric_type(inner) {
                            bounds
                        } else {
                            Bounds::default()
                        };
                        schema_for_type(inner, item_bounds, None)
                    } else {
                        quote!(::serde_json::Value::Object(::serde_json::Map::new()))
                    };
                    let desc_insert = push_description_tokens(description);
                    quote! {{
                        let mut __m = ::serde_json::Map::new();
                        __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("array"));
                        __m.insert(::std::string::String::from("items"), #item_schema);
                        __m.insert(::std::string::String::from("uniqueItems"), ::serde_json::Value::from(true));
                        #desc_insert
                        ::serde_json::Value::Object(__m)
                    }}
                }
                "BTreeMap" | "HashMap" => {
                    let val_schema = if let Some(val_ty) = nth_type_arg(&last.arguments, 1) {
                        schema_for_type(val_ty, Bounds::default(), None)
                    } else {
                        quote!(::serde_json::Value::Object(::serde_json::Map::new()))
                    };
                    let desc_insert = push_description_tokens(description);
                    quote! {{
                        let mut __m = ::serde_json::Map::new();
                        __m.insert(::std::string::String::from("type"), ::serde_json::Value::from("object"));
                        __m.insert(::std::string::String::from("additionalProperties"), #val_schema);
                        #desc_insert
                        ::serde_json::Value::Object(__m)
                    }}
                }
                "Box" | "Arc" | "Rc" | "Cow" => {
                    if let Some(inner) = first_type_arg(&last.arguments) {
                        schema_for_type(inner, bounds, description)
                    } else {
                        primitive_schema("object", bounds, description)
                    }
                }
                "Option" => {
                    if let Some(inner) = extract_option_inner(ty) {
                        schema_for_type(inner, bounds, description)
                    } else {
                        primitive_schema("object", bounds, description)
                    }
                }
                "Vec2" | "DVec2" => fixed_array_schema("number", 2, bounds, description),
                "Vec3" | "Vec3A" | "DVec3" => fixed_array_schema("number", 3, bounds, description),
                "Vec4" | "DVec4" | "Quat" | "DQuat" => {
                    fixed_array_schema("number", 4, bounds, description)
                }
                "IVec2" | "UVec2" => fixed_array_schema("integer", 2, bounds, description),
                "IVec3" | "UVec3" => fixed_array_schema("integer", 3, bounds, description),
                "IVec4" | "UVec4" => fixed_array_schema("integer", 4, bounds, description),
                "BVec2" => fixed_array_schema("boolean", 2, Bounds::default(), description),
                "BVec3" => fixed_array_schema("boolean", 3, Bounds::default(), description),
                "BVec4" => fixed_array_schema("boolean", 4, Bounds::default(), description),
                "Mat2" | "DMat2" => fixed_array_schema("number", 4, bounds, description),
                "Mat3" | "Mat3A" | "DMat3" => fixed_array_schema("number", 9, bounds, description),
                "Mat4" | "DMat4" => fixed_array_schema("number", 16, bounds, description),
                "Value"
                    if tp.path.segments.len() >= 2
                        && tp.path.segments[tp.path.segments.len() - 2].ident == "serde_json" =>
                {
                    let desc_insert = push_description_tokens(description);
                    quote! {{
                        let mut __m = ::serde_json::Map::new();
                        #desc_insert
                        ::serde_json::Value::Object(__m)
                    }}
                }
                _ => {
                    let b = if bounds.is_empty() {
                        Bounds::default()
                    } else {
                        bounds
                    };
                    primitive_schema("object", b, description)
                }
            }
        }
        _ => primitive_schema("object", bounds, description),
    }
}

fn extract_doc_comment(attrs: &[Attribute]) -> String {
    let mut lines = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("doc") {
            continue;
        }
        if let Meta::NameValue(nv) = &attr.meta
            && let Expr::Lit(expr_lit) = &nv.value
            && let Lit::Str(lit) = &expr_lit.lit
        {
            lines.push(lit.value().trim().to_string());
        }
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn parse_struct_pe_attrs(attrs: &[Attribute]) -> syn::Result<StructPeAttrs> {
    let mut out = StructPeAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("pe") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("name") {
                let lit: syn::LitStr = meta.value()?.parse()?;
                if out.name.is_some() {
                    return Err(meta.error("duplicate `name` in #[pe(...)]"));
                }
                out.name = Some(lit.value());
                Ok(())
            } else if meta.path.is_ident("summary") {
                let lit: syn::LitStr = meta.value()?.parse()?;
                if out.summary.is_some() {
                    return Err(meta.error("duplicate `summary` in #[pe(...)]"));
                }
                out.summary = Some(lit.value());
                Ok(())
            } else {
                Err(meta
                    .error("unsupported #[pe(...)] struct attribute; expected `name` or `summary`"))
            }
        })?;
    }
    Ok(out)
}

fn parse_field_pe_attrs(attrs: &[Attribute]) -> syn::Result<FieldPeAttrs> {
    let mut out = FieldPeAttrs::default();
    let mut bounds_span = None;
    for attr in attrs {
        if !attr.path().is_ident("pe") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("min") {
                let val = parse_bound_number(meta.value()?)?;
                if out.min.is_some() {
                    return Err(meta.error("duplicate `min` in #[pe(...)]"));
                }
                out.min = Some(val);
                bounds_span = Some(meta.path.get_ident().map_or_else(
                    proc_macro2::Span::call_site,
                    syn::Ident::span,
                ));
                Ok(())
            } else if meta.path.is_ident("max") {
                let val = parse_bound_number(meta.value()?)?;
                if out.max.is_some() {
                    return Err(meta.error("duplicate `max` in #[pe(...)]"));
                }
                out.max = Some(val);
                bounds_span = Some(meta.path.get_ident().map_or_else(
                    proc_macro2::Span::call_site,
                    syn::Ident::span,
                ));
                Ok(())
            } else if meta.path.is_ident("name") {
                let lit: syn::LitStr = meta.value()?.parse()?;
                if out.name.is_some() {
                    return Err(meta.error("duplicate `name` in #[pe(...)]"));
                }
                out.name = Some(lit.value());
                Ok(())
            } else if meta.path.is_ident("summary") || meta.path.is_ident("description") {
                let lit: syn::LitStr = meta.value()?.parse()?;
                if out.description.is_some() {
                    return Err(meta.error("duplicate `summary`/`description` in #[pe(...)]"));
                }
                out.description = Some(lit.value());
                Ok(())
            } else if meta.path.is_ident("schema") {
                let lit: syn::LitStr = meta.value()?.parse()?;
                if out.schema.is_some() {
                    return Err(meta.error("duplicate `schema` in #[pe(...)]"));
                }
                out.schema = Some(lit.parse()?);
                Ok(())
            } else if meta.path.is_ident("skip") {
                out.skip = true;
                Ok(())
            } else {
                Err(meta.error(
                    "unsupported #[pe(...)] field attribute; expected `min`, `max`, `name`, `summary`, `description`, `schema`, or `skip`",
                ))
            }
        })?;
    }
    if out.schema.is_some() && (out.min.is_some() || out.max.is_some()) {
        return Err(syn::Error::new(
            bounds_span.unwrap_or_else(proc_macro2::Span::call_site),
            "#[pe(schema = ...)] has bounds of its own; leave out `min` and `max`",
        ));
    }
    if let (Some(min), Some(max)) = (out.min, out.max)
        && min.is_greater_than(max)
    {
        return Err(syn::Error::new(
            bounds_span.unwrap_or_else(proc_macro2::Span::call_site),
            "#[pe(min = ..., max = ...)] has reversed bounds (min > max)",
        ));
    }
    Ok(out)
}

fn parse_bound_number(input: syn::parse::ParseStream<'_>) -> syn::Result<BoundNumber> {
    let neg = if input.peek(syn::Token![-]) {
        let _: syn::Token![-] = input.parse()?;
        true
    } else if input.peek(syn::Token![+]) {
        let _: syn::Token![+] = input.parse()?;
        false
    } else {
        false
    };

    let lookahead = input.lookahead1();
    if lookahead.peek(syn::LitFloat) {
        let lit: syn::LitFloat = input.parse()?;
        let mut v: f64 = lit
            .base10_digits()
            .parse()
            .map_err(|e| syn::Error::new(lit.span(), e))?;
        if neg {
            v = -v;
        }
        if !v.is_finite() {
            return Err(syn::Error::new(lit.span(), "bound must be a finite number"));
        }
        Ok(BoundNumber::Float(v))
    } else if lookahead.peek(syn::LitInt) {
        let lit: syn::LitInt = input.parse()?;
        let digits = lit.base10_digits();
        let v: i128 = if neg {
            format!("-{digits}")
                .parse()
                .map_err(|e| syn::Error::new(lit.span(), e))?
        } else {
            digits.parse().map_err(|e| syn::Error::new(lit.span(), e))?
        };
        Ok(BoundNumber::Int(v))
    } else {
        Err(lookahead.error())
    }
}

fn skip_serde_meta_rest(meta: &syn::meta::ParseNestedMeta<'_>) -> syn::Result<()> {
    if meta.input.peek(syn::Token![=]) {
        let _: syn::Token![=] = meta.input.parse()?;
        let _: syn::Expr = meta.input.parse()?;
    } else if meta.input.peek(syn::token::Paren) {
        let content;
        syn::parenthesized!(content in meta.input);
        let _: TokenStream = content.parse()?;
    }
    Ok(())
}

fn parse_struct_serde_rename_all(attrs: &[Attribute]) -> syn::Result<Option<RenameRule>> {
    let mut rule = None;
    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename_all") {
                if meta.input.peek(syn::Token![=]) {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    rule = RenameRule::from_str(&lit.value());
                    Ok(())
                } else if meta.input.peek(syn::token::Paren) {
                    let mut ser = None;
                    let mut de = None;
                    meta.parse_nested_meta(|inner| {
                        if inner.path.is_ident("serialize") {
                            let lit: syn::LitStr = inner.value()?.parse()?;
                            ser = RenameRule::from_str(&lit.value());
                            Ok(())
                        } else if inner.path.is_ident("deserialize") {
                            let lit: syn::LitStr = inner.value()?.parse()?;
                            de = RenameRule::from_str(&lit.value());
                            Ok(())
                        } else {
                            skip_serde_meta_rest(&inner)
                        }
                    })?;
                    rule = ser.or(de);
                    Ok(())
                } else {
                    Ok(())
                }
            } else {
                skip_serde_meta_rest(&meta)
            }
        })?;
    }
    Ok(rule)
}

fn parse_field_serde_attrs(attrs: &[Attribute]) -> syn::Result<SerdeFieldAttrs> {
    let mut out = SerdeFieldAttrs::default();
    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                if meta.input.peek(syn::Token![=]) {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    out.rename = Some(lit.value());
                    Ok(())
                } else if meta.input.peek(syn::token::Paren) {
                    let mut ser = None;
                    let mut de = None;
                    meta.parse_nested_meta(|inner| {
                        if inner.path.is_ident("serialize") {
                            let lit: syn::LitStr = inner.value()?.parse()?;
                            ser = Some(lit.value());
                            Ok(())
                        } else if inner.path.is_ident("deserialize") {
                            let lit: syn::LitStr = inner.value()?.parse()?;
                            de = Some(lit.value());
                            Ok(())
                        } else {
                            skip_serde_meta_rest(&inner)
                        }
                    })?;
                    out.rename = ser.or(de);
                    Ok(())
                } else {
                    Ok(())
                }
            } else if meta.path.is_ident("skip") {
                out.skip = true;
                skip_serde_meta_rest(&meta)
            } else if meta.path.is_ident("skip_serializing") {
                out.skip_serializing = true;
                skip_serde_meta_rest(&meta)
            } else if meta.path.is_ident("skip_deserializing") {
                out.skip_deserializing = true;
                skip_serde_meta_rest(&meta)
            } else {
                skip_serde_meta_rest(&meta)
            }
        })?;
    }
    Ok(out)
}

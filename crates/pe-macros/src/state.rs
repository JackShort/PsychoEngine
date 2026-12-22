use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, parse_quote};

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    if matches!(input.data, Data::Union(_)) {
        return Err(syn::Error::new_spanned(
            &input.ident,
            "#[derive(PluginState)] cannot be derived for unions",
        ));
    }

    let ident = &input.ident;
    let mut generics = input.generics.clone();
    {
        let where_clause = generics.make_where_clause();
        where_clause.predicates.push(parse_quote! {
            Self: ::std::clone::Clone
                + ::serde::Serialize
                + ::serde::de::DeserializeOwned
                + ::std::marker::Send
                + ::std::marker::Sync
                + 'static
        });
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    Ok(quote! {
        impl #impl_generics ::world::plugin::PluginState for #ident #ty_generics #where_clause {
            fn as_any(&self) -> &dyn ::std::any::Any {
                self
            }

            fn as_any_mut(&mut self) -> &mut dyn ::std::any::Any {
                self
            }

            fn clone_box(&self) -> ::std::boxed::Box<dyn ::world::plugin::PluginState> {
                ::std::boxed::Box::new(::std::clone::Clone::clone(self))
            }

            fn snapshot(&self) -> ::std::vec::Vec<u8> {
                ::serde_json::to_vec(self).expect("serializable plugin state")
            }

            fn restore(&mut self, bytes: &[u8]) -> ::world::Result<()> {
                let restored: Self = ::world::parse_json_slice(bytes)?;
                *self = restored;
                ::std::result::Result::Ok(())
            }
        }
    })
}

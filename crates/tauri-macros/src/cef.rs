// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use proc_macro::TokenStream;
use quote::quote;
use syn::{Ident, ItemFn, parse_macro_input};

pub fn entry_point(attributes: TokenStream, item: TokenStream) -> TokenStream {
  let bootstrap = if attributes.is_empty() {
    false
  } else {
    let mode = parse_macro_input!(attributes as Ident);
    if mode != "windows_bootstrap" {
      return syn::Error::new(mode.span(), "expected windows_bootstrap")
        .into_compile_error()
        .into();
    }
    true
  };
  let mut function = parse_macro_input!(item as ItemFn);
  let original_block = function.block.clone();

  let has_return_type = function.sig.output != syn::ReturnType::Default;
  let process_check = if has_return_type {
    quote! {
      // Check if this is the browser process
      let is_browser_process = !std::env::args()
        .any(|arg| arg.starts_with("--type="));

      if !is_browser_process {
        ::tauri_runtime_cef::run_cef_helper_process();
        return Default::default();
      }
    }
  } else {
    quote! {
      // Check if this is the browser process
      let is_browser_process = !std::env::args()
        .any(|arg| arg.starts_with("--type="));

      if !is_browser_process {
        ::tauri_runtime_cef::run_cef_helper_process();
        return;
      }
    }
  };

  function.block = syn::parse2(quote! {
    {
      #process_check
      #original_block
    }
  })
  .expect("Failed to parse block");

  if bootstrap {
    if has_return_type
      || !function.sig.inputs.is_empty()
      || function.sig.asyncness.is_some()
      || function.sig.unsafety.is_some()
      || !function.sig.generics.params.is_empty()
    {
      return syn::Error::new_spanned(
        &function.sig,
        "windows_bootstrap requires a synchronous safe fn()",
      )
      .into_compile_error()
      .into();
    }
    let entry = &function.sig.ident;
    return quote! {
      #function

      #[cfg(windows)]
      #[unsafe(no_mangle)]
      unsafe extern "C" fn RunWinMain(
        _instance: *mut ::std::ffi::c_void,
        _command_line: *const u8,
        _command_show: i32,
        broker: *mut u8,
      ) -> i32 {
        let Some(broker) = ::std::ptr::NonNull::new(broker) else {
          return 1;
        };
        // SAFETY: the CEF bootstrap owns the sandbox information for this call.
        unsafe { ::tauri_runtime_cef::with_windows_bootstrap(broker, #entry) };
        0
      }
    }.into();
  }
  quote!(#function).into()
}

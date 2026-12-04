// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

package app.tauri.webview

import android.webkit.WebView
import app.tauri.plugin.PluginWebView

internal class AndroidWebView(override val view: WebView) : PluginWebView {
  override fun canGoBack() = view.canGoBack()
  override fun goBack() = view.goBack()
}

internal fun asPluginWebView(view: Any): PluginWebView = when (view) {
  is PluginWebView -> view
  is WebView -> AndroidWebView(view)
  else -> throw IllegalArgumentException("Unsupported plugin webview: ${view.javaClass.name}")
}

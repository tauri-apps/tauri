// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

package app.tauri.plugin

import android.view.View

/** A plugin's webview. Access it on the Android UI thread. */
interface PluginWebView {
  /** The runtime's native browser view. */
  val view: View

  fun canGoBack(): Boolean
  fun goBack()
}

// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

package app.tauri

import android.app.Activity
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Plugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.PluginManager
import java.util.concurrent.ConcurrentHashMap

@TauriPlugin
class AppPlugin(activity: Activity): Plugin(activity) {
  private val BACK_BUTTON_EVENT = "back-button"

  private class ActivityBackState(
    val callback: OnBackPressedCallback,
    @Volatile var webView: WebView? = null
  )

  private val backStates = ConcurrentHashMap<AppCompatActivity, ActivityBackState>()

  // Enabled only while the webview can go back or the app listens for `back-button`, so
  // that otherwise the system handles back and can play its predictive back animation.
  private fun createBackCallback(activity: AppCompatActivity): OnBackPressedCallback =
    object : OnBackPressedCallback(false) {
      override fun handleOnBackPressed() {
        val webView = backStates[activity]?.webView
        if (!hasListener(BACK_BUTTON_EVENT)) {
          if (webView?.canGoBack() == true) {
            webView.goBack()
          } else {
            this.isEnabled = false
            activity.onBackPressedDispatcher.onBackPressed()
            updateCallback(activity)
          }
        } else {
          val data = JSObject().apply {
            put("canGoBack", webView?.canGoBack() ?: false)
          }
          trigger(BACK_BUTTON_EVENT, data)
        }
      }
    }

  override fun onWebViewCreated(webView: WebView) {
    val activity = webView.context as? AppCompatActivity ?: return
    val existing = backStates[activity]
    if (existing != null) {
      existing.webView = webView
      updateCallback(activity)
      return
    }

    val state = ActivityBackState(createBackCallback(activity), webView)
    backStates[activity] = state
    activity.runOnUiThread {
      if (activity.isDestroyed) {
        backStates.remove(activity, state)
        return@runOnUiThread
      }
      val current = backStates[activity] ?: return@runOnUiThread
      activity.onBackPressedDispatcher.addCallback(activity, current.callback)
      current.callback.isEnabled = shouldEnableCallback(current)
    }
  }

  override fun onWebViewHistoryChanged(webView: WebView) {
    val activity = webView.context as? AppCompatActivity ?: return
    updateCallback(activity)
  }

  override fun onDestroy(activity: AppCompatActivity) {
    backStates.remove(activity)?.callback?.remove()
  }

  @Command
  override fun registerListener(invoke: Invoke) {
    super.registerListener(invoke)
    updateAllCallbacks()
  }

  @Command
  override fun removeListener(invoke: Invoke) {
    super.removeListener(invoke)
    updateAllCallbacks()
  }

  private fun shouldEnableCallback(state: ActivityBackState): Boolean =
    hasListener(BACK_BUTTON_EVENT) || state.webView?.canGoBack() == true

  private fun updateCallback(activity: AppCompatActivity) {
    activity.runOnUiThread {
      val state = backStates[activity] ?: return@runOnUiThread
      state.callback.isEnabled = shouldEnableCallback(state)
    }
  }

  private fun updateAllCallbacks() {
    for (activity in backStates.keys) {
      updateCallback(activity)
    }
  }

  // Called by the Rust side when the app exits so the activity (and any other activity
  // of the task, i.e. other windows) is closed gracefully instead of the process being killed
  @Command
  fun exit(invoke: Invoke) {
    invoke.resolve()
    PluginManager.activity?.finishAffinity()
  }
}

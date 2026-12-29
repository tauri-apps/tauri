// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

package app.tauri.plugin

import android.app.Activity
import android.content.Intent
import android.webkit.WebView
import androidx.activity.result.IntentSenderRequest
import androidx.core.app.ActivityCompat
import app.tauri.PermissionHelper
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.webview.asPluginWebView
import com.fasterxml.jackson.databind.ObjectMapper
import java.lang.reflect.Method
import androidx.core.content.edit

class PluginHandle(
  private val manager: PluginManager,
  val name: String,
  val instance: Plugin,
  val config: String,
  val jsonMapper: ObjectMapper
) {
  private val commands: HashMap<String, CommandData> = HashMap()
  private val permissionCallbackMethods: HashMap<String, Method> = HashMap()
  private val startActivityCallbackMethods: HashMap<String, Method> = HashMap()
  var annotation: TauriPlugin?
  var loaded = false

  init {
    indexMethods()
    instance.handle = this
    annotation = instance.javaClass.getAnnotation(TauriPlugin::class.java)
  }

  fun load(webView: WebView) {
    load(asPluginWebView(webView))
  }

  fun load(webView: PluginWebView) {
    instance.load(webView)
    loaded = true
  }

  fun startActivityForResult(invoke: Invoke, intent: Intent, callbackName: String) {
    val callback = activityCallback(invoke, callbackName)
    if (invoke.isContextual) {
      launchContextual(invoke) { origin, onOriginDestroyed ->
        manager.startActivityForResult(origin, intent, callback, onOriginDestroyed)
      }
    } else {
      manager.startActivityForResult(intent, callback)
    }
  }

  fun startIntentSenderForResult(
    invoke: Invoke,
    intentSender: IntentSenderRequest,
    callbackName: String
  ) {
    val callback = activityCallback(invoke, callbackName)
    if (invoke.isContextual) {
      launchContextual(invoke) { origin, onOriginDestroyed ->
        manager.startIntentSenderForResult(origin, intentSender, callback, onOriginDestroyed)
      }
    } else {
      manager.startIntentSenderForResult(intentSender, callback)
    }
  }

  private fun activityCallback(invoke: Invoke, callbackName: String) =
    PluginManager.ActivityResultCallback { result ->
      val method = startActivityCallbackMethods[callbackName]
      if (method != null) {
        method.isAccessible = true
        method(instance, invoke, result)
      }
    }

  private fun launchContextual(
    invoke: Invoke,
    launch: (origin: Activity, onOriginDestroyed: () -> Unit) -> Unit
  ) {
    try {
      val origin = invoke.activity ?: throw OriginUnavailableException()
      launch(origin) {
        invoke.reject(OriginUnavailableException().message, "ORIGIN_UNAVAILABLE")
      }
    } catch (e: OriginUnavailableException) {
      invoke.reject(e.message, "ORIGIN_UNAVAILABLE")
    } catch (e: ResultPendingException) {
      invoke.reject(e.message, "RESULT_PENDING")
    }
  }

  fun requestPermissions(
    invoke: Invoke,
    permissions: Array<String>,
    callbackName: String
  ) {
    manager.requestPermissions(permissions) { result ->
      if (validatePermissions(invoke, result)) {
        val method = permissionCallbackMethods[callbackName]
        if (method != null) {
          method.isAccessible = true
          method(instance, invoke)
        }
      }
    }
  }

  /**
   * Saves permission states and rejects if permissions were not correctly defined in
   * the AndroidManifest.xml file.
   *
   * @param permissions
   * @return true if permissions were saved and defined correctly, false if not
   */
  private fun validatePermissions(
    invoke: Invoke,
    permissions: Map<String, Boolean>
  ): Boolean {
    val activity = manager.activity!!
    val prefs =
      activity.getSharedPreferences("PluginPermStates", Activity.MODE_PRIVATE)
    for ((permString, isGranted) in permissions) {
      if (isGranted) {
        // Permission granted. If previously denied, remove cached state
        val state = prefs.getString(permString, null)
        if (state != null) {
          prefs.edit {
            remove(permString)
          }
        }
      } else {
        prefs.edit {
          if (ActivityCompat.shouldShowRequestPermissionRationale(
              activity,
              permString
            )
          ) {
            // Permission denied, can prompt again with rationale
            putString(permString, PermissionState.PROMPT_WITH_RATIONALE.toString())
          } else {
            // Permission denied permanently, store this state for future reference
            putString(permString, PermissionState.DENIED.toString())
          }
        }
      }
    }
    val permStrings = permissions.keys.toTypedArray()
    if (!PermissionHelper.hasDefinedPermissions(activity, permStrings)) {
      val builder = StringBuilder()
      builder.append("Missing the following permissions in AndroidManifest.xml:\n")
      val missing = PermissionHelper.getUndefinedPermissions(activity, permStrings)
      for (perm in missing) {
        builder.append(
          """
                $perm

                """.trimIndent()
        )
      }
      invoke.reject(builder.toString())
      return false
    }
    return true
  }

  @Throws(
    InvalidCommandException::class,
    IllegalAccessException::class
  )
  fun invoke(invoke: Invoke) {
    val methodMeta = commands[invoke.command]
      ?: throw InvalidCommandException("No command " + invoke.command + " found for plugin " + instance.javaClass.name)
    methodMeta.method.invoke(instance, invoke)
  }

  private fun indexMethods() {
    val methods = mutableListOf<Method>()
    var pluginCursor: Class<*> = instance.javaClass
    while (pluginCursor.name != Any::class.java.name) {
      methods.addAll(listOf(*pluginCursor.declaredMethods))
      pluginCursor = pluginCursor.superclass
    }

    for (method in methods) {
      if (method.isAnnotationPresent(Command::class.java)) {
        val command = method.getAnnotation(Command::class.java) ?: continue
        val methodMeta = CommandData(method, command)
        commands[method.name] = methodMeta
      }

      if (method.isAnnotationPresent(ActivityCallback::class.java)) {
        startActivityCallbackMethods[method.name] = method
      }

      if (method.isAnnotationPresent(PermissionCallback::class.java)) {
        permissionCallbackMethods[method.name] = method
      }
    }
  }
}

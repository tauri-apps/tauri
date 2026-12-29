// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT
package app.tauri.cef;

import android.Manifest;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.core.content.ContextCompat;
import com.google.androidgamesdk.GameActivity;
import app.tauri.JniMethod;
import app.tauri.plugin.PluginManager;
import app.tauri.plugin.PluginWebView;
import org.cef.CefBrowserView;
import java.util.ArrayDeque;
import java.util.ArrayList;

/** A GameActivity for winit with an Android view container for CEF. */
public class CefActivity extends GameActivity {
    private FrameLayout cefContainer;
    private PluginWebView webView;
    private long onDestroyTask;
    private boolean cefDestroyed;
    private ActivityResultLauncher<String[]> permissionLauncher;
    private final ArrayDeque<AndroidPermissionRequest> permissionRequests = new ArrayDeque<>();

    private static class AndroidPermissionRequest {
        final String[] permissions;
        final long callback;
        final boolean geolocation;

        AndroidPermissionRequest(String[] permissions, long callback, boolean geolocation) {
            this.permissions = permissions;
            this.callback = callback;
            this.geolocation = geolocation;
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        PluginManager.INSTANCE.onCreate(this);

        permissionLauncher = registerForActivityResult(
                new ActivityResultContracts.RequestMultiplePermissions(), result -> {
                    AndroidPermissionRequest request = permissionRequests.poll();
                    if (request == null) return;

                    boolean granted = true;
                    for (String permission : request.permissions) {
                        granted &= Boolean.TRUE.equals(result.get(permission));
                    }

                    if (request.geolocation && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                        granted |= ContextCompat.checkSelfPermission(this,
                                Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED;
                    }

                    launchNextPermissionRequest();
                    nativePermissionResult(request.callback, granted);
                });

        cefContainer = new FrameLayout(this);
        addContentView(cefContainer, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
    }

    @JniMethod
    public PluginManager getPluginManager() { return PluginManager.INSTANCE; }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        PluginManager.INSTANCE.onNewIntent(intent);
    }

    @Override
    protected void onRestart() {
        super.onRestart();
        PluginManager.INSTANCE.onRestart(this);
    }

    @Override
    protected void onResume() {
        super.onResume();
        PluginManager.INSTANCE.onResume(this);
    }

    @Override
    protected void onPause() {
        super.onPause();
        PluginManager.INSTANCE.onPause(this);
    }

    @Override
    protected void onStop() {
        super.onStop();
        PluginManager.INSTANCE.onStop(this);
    }

    @Override
    protected void onDestroy() {
        while (!permissionRequests.isEmpty()) {
            nativePermissionResult(permissionRequests.remove().callback, false);
        }

        PluginManager.INSTANCE.onDestroy(this);
        webView = null;

        // GameActivity joins the native loop in super.onDestroy(). Notify it
        // first, since winit currently does not forward Android's destroy event.
        long task;
        synchronized (this) {
            cefDestroyed = true;
            task = onDestroyTask;
            onDestroyTask = 0;
        }
        if (task != 0) nativeRunTask(task);

        super.onDestroy();
    }

    @Override
    public void onConfigurationChanged(Configuration configuration) {
        super.onConfigurationChanged(configuration);
        PluginManager.INSTANCE.onConfigurationChanged(configuration);
    }

    @JniMethod
    public FrameLayout getCefContainer() { return cefContainer; }

    @JniMethod
    public PluginWebView setWebView(CefBrowserView view) {
        webView = new PluginWebView() {
            @Override
            public CefBrowserView getView() { return view; }

            @Override
            public boolean canGoBack() {
                return view.getWebContents().getNavigationController().canGoBack();
            }

            @Override
            public void goBack() {
                view.getWebContents().getNavigationController().goBack();
            }
        };
        return webView;
    }

    @JniMethod
    public PluginWebView getWebView() { return webView; }

    @JniMethod
    public void onWebViewHistoryChanged() {
        if (webView != null) PluginManager.INSTANCE.onWebViewHistoryChanged(webView);
    }

    @JniMethod
    public void postCefTask(long task) {
        runOnUiThread(() -> nativeRunTask(task));
    }

    @JniMethod
    public synchronized boolean setOnDestroyTask(long task) {
        if (onDestroyTask != 0) return false;
        if (cefDestroyed) nativeRunTask(task);
        else onDestroyTask = task;
        return true;
    }

    @JniMethod
    public void requestMediaPermissions(boolean audio, boolean video, long callback) {
        ArrayList<String> permissions = new ArrayList<>();
        if (audio) {
            permissions.add(Manifest.permission.MODIFY_AUDIO_SETTINGS);
            permissions.add(Manifest.permission.RECORD_AUDIO);
        }
        if (video) permissions.add(Manifest.permission.CAMERA);

        requestAndroidPermissions(permissions, callback, false);
    }

    @JniMethod
    public void requestGeolocationPermissions(long callback) {
        ArrayList<String> permissions = new ArrayList<>();
        try {
            String[] declared = getPackageManager().getPackageInfo(
                    getPackageName(), PackageManager.GET_PERMISSIONS).requestedPermissions;
            if (declared != null) {
                for (String permission : declared) {
                    if (Manifest.permission.ACCESS_COARSE_LOCATION.equals(permission)
                            || Manifest.permission.ACCESS_FINE_LOCATION.equals(permission)) {
                        permissions.add(permission);
                    }
                }
            }
        } catch (PackageManager.NameNotFoundException ignored) {
        }

        if (permissions.isEmpty()) {
            nativePermissionResult(callback, false);
            return;
        }

        requestAndroidPermissions(permissions, callback, true);
    }

    private void requestAndroidPermissions(
            ArrayList<String> permissions, long callback, boolean geolocation) {
        if (isFinishing() || isDestroyed()) {
            nativePermissionResult(callback, false);
            return;
        }

        boolean granted = true;
        for (String permission : permissions) {
            granted &= ContextCompat.checkSelfPermission(this, permission)
                    == PackageManager.PERMISSION_GRANTED;
        }
        if (granted) {
            nativePermissionResult(callback, true);
            return;
        }

        permissionRequests.add(new AndroidPermissionRequest(
                permissions.toArray(new String[0]), callback, geolocation));
        if (permissionRequests.size() == 1) launchNextPermissionRequest();
    }

    private void launchNextPermissionRequest() {
        AndroidPermissionRequest next = permissionRequests.peek();
        if (next != null) permissionLauncher.launch(next.permissions);
    }

    private static native void nativeRunTask(long task);
    private static native void nativePermissionResult(long callback, boolean granted);
}

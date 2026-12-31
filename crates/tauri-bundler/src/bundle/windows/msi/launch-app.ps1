# Copyright 2019-2024 Tauri Programme within The Commons Conservancy
# SPDX-License-Identifier: Apache-2.0
# SPDX-License-Identifier: MIT
param(
    [Parameter(Mandatory = $true)]
    [string] $AppPath,
    [string] $Arguments = '',
    [string] $WorkingDirectory = ''
)

# Starts the installed app through the desktop shell instead of letting msiexec
# create the process directly. Windows Installer enforces redirection trust in
# its token and every process it starts inherits it, so the app and its child
# processes could not traverse symlinks and junctions created by the user and
# failed with ERROR_UNTRUSTED_MOUNT_POINT (os error 448). The desktop shell
# (explorer.exe) creates the process with the user's own token, like a Start
# menu launch does. This is the ExecInExplorer pattern:
# IShellWindows::FindWindowSW -> IShellBrowser::QueryActiveShellView ->
# IShellFolderViewDual::Application -> IShellDispatch2::ShellExecute.
# Falls back to a direct launch when no interactive shell is available.
# See https://github.com/tauri-apps/tauri/issues/16642

$ErrorActionPreference = 'Stop'

try {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

namespace Tauri.Msi {
    internal static class ShellLauncher {
        internal static void Launch(string appPath, string arguments, string workingDirectory) {
            var shellWindows = (IShellWindows)new ShellWindowsClass();

            object location = 0;
            object locationRoot = null;
            int hwnd;
            var serviceProvider = (IServiceProvider)shellWindows.FindWindowSW(ref location, ref locationRoot, 8, out hwnd, 1);

            var browserService = new Guid("4C96BE40-915C-11CF-99D3-00AA004AE837");
            var browserInterface = typeof(IShellBrowser).GUID;
            var shellBrowser = (IShellBrowser)serviceProvider.QueryService(ref browserService, ref browserInterface);

            var dispatchInterface = typeof(IDispatch).GUID;
            var folderView = (IShellFolderViewDual)shellBrowser.QueryActiveShellView().GetItemObject(0, ref dispatchInterface);
            var shellDispatch = (IShellDispatch2)folderView.Application;

            shellDispatch.ShellExecute(appPath, arguments, workingDirectory, "", 1);
        }
    }

    [ComImport]
    [Guid("9BA05972-F6A8-11CF-A442-00A0C90A8F39")]
    [ClassInterface(ClassInterfaceType.None)]
    internal class ShellWindowsClass { }

    [ComImport]
    [Guid("85CB6900-4D95-11CF-960C-0080C7F4EE85")]
    [InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    internal interface IShellWindows {
        [return: MarshalAs(UnmanagedType.IDispatch)]
        object FindWindowSW([MarshalAs(UnmanagedType.Struct)] ref object pvarLoc, [MarshalAs(UnmanagedType.Struct)] ref object pvarLocRoot, int swClass, out int pHwnd, int swfwOptions);
    }

    [ComImport]
    [Guid("6D5140C1-7436-11CE-8034-00AA006009FA")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IServiceProvider {
        [return: MarshalAs(UnmanagedType.Interface)]
        object QueryService(ref Guid guidService, ref Guid riid);
    }

    [ComImport]
    [Guid("000214E2-0000-0000-C000-000000000046")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IShellBrowser {
        void GetWindow();
        void ContextSensitiveHelp();
        void InsertMenusSB();
        void SetMenuSB();
        void RemoveMenusSB();
        void SetStatusTextSB();
        void EnableModelessSB();
        void TranslateAcceleratorSB();
        void BrowseObject();
        void GetViewStateStream();
        void GetControlWindow();
        void SendControlMsg();
        IShellView QueryActiveShellView();
    }

    [ComImport]
    [Guid("000214E3-0000-0000-C000-000000000046")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    internal interface IShellView {
        void GetWindow();
        void ContextSensitiveHelp();
        void TranslateAccelerator();
        void EnableModeless();
        void UIActivate();
        void Refresh();
        void CreateViewWindow();
        void DestroyViewWindow();
        void GetCurrentInfo();
        void AddPropertySheetPages();
        void SaveViewState();
        void SelectItem();
        [return: MarshalAs(UnmanagedType.Interface)]
        object GetItemObject(uint aspectOfView, ref Guid riid);
    }

    [ComImport]
    [Guid("E7A1AF80-4D96-11CF-960C-0080C7F4EE85")]
    [InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    internal interface IShellFolderViewDual {
        [return: MarshalAs(UnmanagedType.IDispatch)]
        object Application { get; }
    }

    [ComImport]
    [Guid("A4C6892C-3BA9-11D2-9DEA-00C04FB16162")]
    [InterfaceType(ComInterfaceType.InterfaceIsIDispatch)]
    internal interface IShellDispatch2 {
        void ShellExecute([MarshalAs(UnmanagedType.BStr)] string file, [MarshalAs(UnmanagedType.Struct)] object arguments, [MarshalAs(UnmanagedType.Struct)] object directory, [MarshalAs(UnmanagedType.Struct)] object operation, [MarshalAs(UnmanagedType.Struct)] object show);
    }
}
'@
    [Tauri.Msi.ShellLauncher]::Launch($AppPath, $Arguments, $WorkingDirectory)
} catch {
    # No shell is running (or the shell launch failed): start the process
    # directly, which is what the installer did before.
    if ($WorkingDirectory) {
        Start-Process -FilePath $AppPath -ArgumentList $Arguments -WorkingDirectory $WorkingDirectory
    } else {
        Start-Process -FilePath $AppPath -ArgumentList $Arguments
    }
}
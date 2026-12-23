// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import WebKit
import os.log

struct RegisterListenerArgs: Decodable {
  let event: String
  let handler: Channel
}

struct RemoveListenerArgs: Decodable {
  let event: String
  let channelId: UInt64
}

open class Plugin: NSObject {
  public let manager: PluginManager = PluginManager.shared
  var config: String = "{}"
  // Listeners are registered and removed on the IPC queue, while plugins
  // trigger events from the main thread or other threads.
  private let listenersLock = NSLock()
  private var listeners = [String: [Channel]]()

  internal func setConfig(_ config: String) {
    self.config = config
  }

  public func parseConfig<T: Decodable>(_ type: T.Type) throws -> T {
    let jsonData = self.config.data(using: .utf8)!
    let decoder = JSONDecoder()
    return try decoder.decode(type, from: jsonData)
  }

  @objc open func load(webview: WKWebView) {}

  @objc open func checkPermissions(_ invoke: Invoke) {
    invoke.resolve()
  }

  @objc open func requestPermissions(_ invoke: Invoke) {
    invoke.resolve()
  }

  public func trigger(_ event: String, data: JSObject) {
    for channel in eventListeners(event) {
      channel.send(data)
    }
  }

  public func trigger<T: Encodable>(_ event: String, data: T) throws {
    for channel in eventListeners(event) {
      try channel.send(data)
    }
  }

  // Returns a copy, so the channels are sent to without holding the lock.
  private func eventListeners(_ event: String) -> [Channel] {
    listenersLock.lock()
    defer { listenersLock.unlock() }
    return listeners[event] ?? []
  }

  @objc func registerListener(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(RegisterListenerArgs.self)

    listenersLock.lock()
    listeners[args.event, default: []].append(args.handler)
    listenersLock.unlock()

    invoke.resolve()
  }

  @objc func removeListener(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(RemoveListenerArgs.self)

    listenersLock.lock()
    if let eventListeners = listeners[args.event] {
      listeners[args.event] = eventListeners.filter { $0.id != args.channelId }
    }
    listenersLock.unlock()

    invoke.resolve()
  }
}

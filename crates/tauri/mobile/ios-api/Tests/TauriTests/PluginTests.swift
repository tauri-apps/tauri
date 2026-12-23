// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import XCTest

@testable import Tauri

final class PluginTests: XCTestCase {
  private func register(
    _ plugin: Plugin, event: String, channelId: UInt64,
    sendChannelData: @escaping (UInt64, String) -> Void = { _, _ in }
  ) throws {
    try plugin.registerListener(
      Invoke(
        command: "registerListener", callback: 0, error: 1, sendResponse: { _, _ in },
        sendChannelData: sendChannelData,
        data: #"{"event":"\#(event)","handler":"__CHANNEL__:\#(channelId)"}"#))
  }

  private func remove(_ plugin: Plugin, event: String, channelId: UInt64) throws {
    try plugin.removeListener(
      Invoke(
        command: "removeListener", callback: 0, error: 1, sendResponse: { _, _ in },
        sendChannelData: { _, _ in },
        data: #"{"event":"\#(event)","channelId":\#(channelId)}"#))
  }

  func testTriggerSendsToRegisteredListeners() throws {
    let plugin = Plugin()
    var received: [UInt64] = []
    let sendChannelData: (UInt64, String) -> Void = { id, _ in received.append(id) }

    try register(plugin, event: "change", channelId: 1, sendChannelData: sendChannelData)
    try register(plugin, event: "change", channelId: 2, sendChannelData: sendChannelData)
    try register(plugin, event: "other", channelId: 3, sendChannelData: sendChannelData)
    plugin.trigger("change", data: JSObject())
    XCTAssertEqual(received, [1, 2])

    received.removeAll()
    try remove(plugin, event: "change", channelId: 1)
    plugin.trigger("change", data: JSObject())
    XCTAssertEqual(received, [2])
  }

  // Plugins trigger events from the main thread or other threads, while the
  // IPC queue registers and removes listeners.
  func testListenersCanChangeWhileEventsAreTriggered() {
    let plugin = Plugin()
    let lock = NSLock()
    var changing = true
    func isChanging() -> Bool {
      lock.lock()
      defer { lock.unlock() }
      return changing
    }

    let triggered = expectation(description: "events triggered")
    triggered.expectedFulfillmentCount = 4
    for _ in 0..<4 {
      Thread {
        while isChanging() {
          plugin.trigger("change", data: JSObject())
        }
        triggered.fulfill()
      }.start()
    }

    for id in UInt64(1)...2000 {
      XCTAssertNoThrow(try register(plugin, event: "change", channelId: id))
      XCTAssertNoThrow(try remove(plugin, event: "change", channelId: id))
    }
    lock.lock()
    changing = false
    lock.unlock()
    wait(for: [triggered], timeout: 60)
  }
}

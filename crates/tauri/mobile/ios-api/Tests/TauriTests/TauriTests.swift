// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import Foundation
import XCTest

@testable import Tauri

final class TauriTests: XCTestCase {
  func testNormalStdoutAndStderrRedirection() {
    let lock = NSLock()
    var logged: [String] = []
    let redirector = StdoutRedirector(redirectStderr: true) { message in
      lock.lock()
      logged.append(message)
      lock.unlock()
    }

    redirector.start()
    defer { redirector.stop() }

    let utf8Line = "Hello 🚀 Tauri\n"
    _ = utf8Line.withCString { Darwin.write(STDOUT_FILENO, $0, strlen($0)) }
    let part1 = "split_"
    let part2 = "line\n"
    _ = part1.withCString { Darwin.write(STDOUT_FILENO, $0, strlen($0)) }
    Thread.sleep(forTimeInterval: 0.05)
    _ = part2.withCString { Darwin.write(STDOUT_FILENO, $0, strlen($0)) }
    let errLine = "stderr_line\n"
    _ = errLine.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }

    Thread.sleep(forTimeInterval: 0.25)

    lock.lock()
    let snapshot = logged
    lock.unlock()

    XCTAssertTrue(snapshot.contains("[stdout] Hello 🚀 Tauri"))
    XCTAssertTrue(snapshot.contains("[stdout] split_line"))
    XCTAssertTrue(snapshot.contains("[stderr] stderr_line"))
  }

  func testOslogPassthroughAndBurstDoesNotDeadlock() {
    var capturePipe: [Int32] = [-1, -1]
    XCTAssertEqual(Darwin.pipe(&capturePipe), 0)
    let savedStderr = dup(STDERR_FILENO)
    dup2(capturePipe[1], STDERR_FILENO)
    close(capturePipe[1])

    var capturedBytes: [UInt8] = []
    let captureDone = DispatchSemaphore(value: 0)
    DispatchQueue.global().async {
      var buf = [UInt8](repeating: 0, count: 4096)
      while true {
        let n = Darwin.read(capturePipe[0], &buf, buf.count)
        if n > 0 {
          capturedBytes.append(contentsOf: buf[0..<n])
        } else {
          break
        }
      }
      close(capturePipe[0])
      captureDone.signal()
    }

    let lock = NSLock()
    var logged: [String] = []
    let redirector = StdoutRedirector(redirectStderr: true) { message in
      lock.lock()
      logged.append(message)
      lock.unlock()
      // Simulate libLogRedirect mirroring os_log back to STDERR_FILENO
      let mirrored = "OSLOG-F88B1A36-2-0-1-0 \(message)\n"
      _ = mirrored.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }
    }
    redirector.start()

    let longOslog = "OSLOG-F88B1A36-2-0-1-0 " + String(repeating: "X", count: 6000) + "\n"
    _ = longOslog.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }
    let concatOslog = "OSLOG-F88B1A36-2OSLOG-F88B1A36-3 payload\n"
    _ = concatOslog.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }
    let mixed = "partial_before_oslogOSLOG-F88B1A36-4 trailing\n"
    _ = mixed.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }

    let burstDone = DispatchSemaphore(value: 0)
    DispatchQueue.global().async {
      let burstLine = "BURST_" + String(repeating: "Z", count: 200) + "\n"
      for i in 0..<700 {
        let line = "\(i):\(burstLine)"
        _ = line.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }
      }
      burstDone.signal()
    }

    XCTAssertEqual(burstDone.wait(timeout: .now() + 5.0), .success)
    Thread.sleep(forTimeInterval: 0.3)
    redirector.stop()

    dup2(savedStderr, STDERR_FILENO)
    close(savedStderr)
    XCTAssertEqual(captureDone.wait(timeout: .now() + 2.0), .success)

    lock.lock()
    let snapshot = logged
    lock.unlock()

    XCTAssertFalse(snapshot.contains { $0.contains("OSLOG-") || $0.contains("XXXXXXXX") })
    XCTAssertTrue(snapshot.contains("[stderr] partial_before_oslog"))

    let captured = String(decoding: capturedBytes, as: UTF8.self)
    XCTAssertTrue(captured.contains(longOslog))
    XCTAssertTrue(captured.contains(concatOslog))
    XCTAssertTrue(captured.contains("OSLOG-F88B1A36-4 trailing\n"))
  }

  func testOsActivityDtModeDetectsMirroringAndAvoidsDeadlock() {
    let previous = getenv("OS_ACTIVITY_DT_MODE").map { String(cString: $0) }
    setenv("OS_ACTIVITY_DT_MODE", "NO", 1)
    defer {
      if let previous = previous {
        setenv("OS_ACTIVITY_DT_MODE", previous, 1)
      } else {
        unsetenv("OS_ACTIVITY_DT_MODE")
      }
    }

    XCTAssertTrue(StdoutRedirector.isOsLogMirroringToStderr())

    let redirector = StdoutRedirector()
    redirector.start()
    defer { redirector.stop() }

    let done = DispatchSemaphore(value: 0)
    DispatchQueue.global().async {
      let line = String(repeating: "A", count: 200) + "\n"
      for _ in 0..<700 {
        _ = line.withCString { Darwin.write(STDOUT_FILENO, $0, strlen($0)) }
        _ = line.withCString { Darwin.write(STDERR_FILENO, $0, strlen($0)) }
      }
      done.signal()
    }

    XCTAssertEqual(done.wait(timeout: .now() + 5.0), .success)
  }
}

// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import Foundation
import MachO
import os.log

class StdoutRedirector {
  private var originalStdout: Int32 = -1
  private var originalStderr: Int32 = -1
  private var stdoutPipe: [Int32] = [-1, -1]
  private var stderrPipe: [Int32] = [-1, -1]
  private var stdoutReadSource: DispatchSourceRead?
  private var stderrReadSource: DispatchSourceRead?
  private var isStarted = false

  private let redirectStderr: Bool
  private let logHandler: (String) -> Void
  private let readQueue = DispatchQueue(
    label: "app.tauri.stdout-redirector.read",
    qos: .utility
  )
  private let logQueue = DispatchQueue(
    label: "app.tauri.stdout-redirector.log",
    qos: .utility
  )
  private let pendingLock = NSLock()
  private var pendingLogCount = 0
  private let maxPendingLogs = 1024

  init(
    redirectStderr: Bool = !StdoutRedirector.isOsLogMirroringToStderr(),
    logHandler: @escaping (String) -> Void = { Logger.info($0) }
  ) {
    self.redirectStderr = redirectStderr
    self.logHandler = logHandler
  }

  /// Returns `true` when Apple's unified logging is already mirroring `os_log`
  /// output back to `STDERR_FILENO`, in which case redirecting `STDERR_FILENO`
  /// into `os_log` would create a feedback loop or deadlock in `writev`.
  static func isOsLogMirroringToStderr() -> Bool {
    // When OS_ACTIVITY_DT_MODE is present in the environment with *any* value
    // (including "NO", "0", or ""), libsystem_trace mirrors every os_log call
    // directly to STDERR_FILENO in plain format without an "OSLOG-" prefix.
    if ProcessInfo.processInfo.environment["OS_ACTIVITY_DT_MODE"] != nil {
      return true
    }

    // Plain Xcode runs inject libLogRedirect.dylib, which hooks os_log and
    // mirrors OSLOG-<uuid> records to STDERR_FILENO while holding an internal
    // lock. Xcode already captures STDERR_FILENO directly in that mode.
    if ProcessInfo.processInfo.environment["DYLD_INSERT_LIBRARIES"]?.contains("libLogRedirect")
      == true
    {
      return true
    }

    for index in 0..<_dyld_image_count() {
      if let name = _dyld_get_image_name(index),
        String(cString: name).contains("libLogRedirect")
      {
        return true
      }
    }

    return false
  }

  func start() {
    guard !isStarted else { return }

    originalStdout = dup(STDOUT_FILENO)
    guard originalStdout >= 0, Darwin.pipe(&stdoutPipe) == 0 else {
      if originalStdout >= 0 {
        close(originalStdout)
        originalStdout = -1
      }
      Logger.error("Failed to create stdout pipe")
      return
    }

    if redirectStderr {
      originalStderr = dup(STDERR_FILENO)
      guard originalStderr >= 0, Darwin.pipe(&stderrPipe) == 0 else {
        close(stdoutPipe[0])
        close(stdoutPipe[1])
        stdoutPipe = [-1, -1]
        close(originalStdout)
        originalStdout = -1
        if originalStderr >= 0 {
          close(originalStderr)
          originalStderr = -1
        }
        Logger.error("Failed to create stderr pipe")
        return
      }
    }

    isStarted = true

    dup2(stdoutPipe[1], STDOUT_FILENO)
    close(stdoutPipe[1])
    stdoutPipe[1] = -1

    stdoutReadSource = createReader(
      readPipe: stdoutPipe[0],
      writeToOriginal: originalStdout,
      label: "stdout",
      filterOslog: false
    )

    if redirectStderr {
      dup2(stderrPipe[1], STDERR_FILENO)
      close(stderrPipe[1])
      stderrPipe[1] = -1

      stderrReadSource = createReader(
        readPipe: stderrPipe[0],
        writeToOriginal: originalStderr,
        label: "stderr",
        filterOslog: true
      )
    }
  }

  func stop() {
    guard isStarted else { return }
    isStarted = false

    if originalStdout >= 0 {
      dup2(originalStdout, STDOUT_FILENO)
    }
    if originalStderr >= 0 {
      dup2(originalStderr, STDERR_FILENO)
    }

    stdoutReadSource?.cancel()
    stderrReadSource?.cancel()
    stdoutReadSource = nil
    stderrReadSource = nil

    // Ensure any in-flight read and log handlers finish before closing the original fds.
    readQueue.sync {}
    logQueue.sync {}

    if originalStdout >= 0 {
      close(originalStdout)
      originalStdout = -1
    }
    if originalStderr >= 0 {
      close(originalStderr)
      originalStderr = -1
    }
    stdoutPipe = [-1, -1]
    stderrPipe = [-1, -1]
  }

  private func createReader(
    readPipe: Int32,
    writeToOriginal: Int32,
    label: String,
    filterOslog: Bool
  ) -> DispatchSourceRead {
    let flags = fcntl(readPipe, F_GETFL, 0)
    if flags >= 0 {
      _ = fcntl(readPipe, F_SETFL, flags | O_NONBLOCK)
    }

    let source = DispatchSource.makeReadSource(
      fileDescriptor: readPipe,
      queue: readQueue
    )

    let bufferSize = 4096
    var buffer = [UInt8](repeating: 0, count: bufferSize)
    let processor = LineStreamProcessor(
      filterOslog: filterOslog,
      onLogLine: { [weak self] line in
        self?.enqueueLog("[\(label)] \(line)", fallbackFd: writeToOriginal)
      },
      onPassthrough: { bytes in
        StdoutRedirector.writeAll(fd: writeToOriginal, bytes: bytes)
      }
    )

    source.setEventHandler {
      while true {
        let bytesRead = Darwin.read(readPipe, &buffer, bufferSize)
        if bytesRead > 0 {
          processor.process(buffer[0..<bytesRead])
        } else if bytesRead == 0 {
          processor.flush()
          source.cancel()
          break
        } else {
          if errno == EINTR {
            continue
          }
          if errno == EAGAIN || errno == EWOULDBLOCK {
            break
          }
          processor.flush()
          source.cancel()
          break
        }
      }
    }

    source.setCancelHandler {
      close(readPipe)
    }

    source.resume()
    return source
  }

  private func enqueueLog(_ message: String, fallbackFd: Int32) {
    pendingLock.lock()
    let shouldEnqueue = pendingLogCount < maxPendingLogs
    if shouldEnqueue {
      pendingLogCount += 1
    }
    pendingLock.unlock()

    if shouldEnqueue {
      logQueue.async { [weak self] in
        guard let self = self else { return }
        self.logHandler(message)
        self.pendingLock.lock()
        self.pendingLogCount -= 1
        self.pendingLock.unlock()
      }
    } else if fallbackFd >= 0 {
      // Never block the pipe reader on os_log; fall back to the original fd
      // when the async log queue is saturated.
      var bytes = Array(message.utf8)
      bytes.append(0x0A)
      StdoutRedirector.writeAll(fd: fallbackFd, bytes: bytes[...])
    }
  }

  private static func writeAll(fd: Int32, bytes: ArraySlice<UInt8>) {
    guard fd >= 0, !bytes.isEmpty else { return }
    bytes.withUnsafeBytes { rawBuffer in
      guard let baseAddress = rawBuffer.baseAddress else { return }
      var totalWritten = 0
      let count = rawBuffer.count
      while totalWritten < count {
        let written = Darwin.write(
          fd,
          baseAddress.advanced(by: totalWritten),
          count - totalWritten
        )
        if written > 0 {
          totalWritten += written
        } else if written < 0 && errno == EINTR {
          continue
        } else {
          break
        }
      }
    }
  }

  private final class LineStreamProcessor {
    private static let oslogPrefix: [UInt8] = Array("OSLOG-".utf8)
    private static let newline: UInt8 = 0x0A
    private static let maxBufferedLineBytes = 4096

    private let filterOslog: Bool
    private let onLogLine: (String) -> Void
    private let onPassthrough: (ArraySlice<UInt8>) -> Void

    private var buffer: [UInt8] = []
    private var passingThroughOslog = false

    init(
      filterOslog: Bool,
      onLogLine: @escaping (String) -> Void,
      onPassthrough: @escaping (ArraySlice<UInt8>) -> Void
    ) {
      self.filterOslog = filterOslog
      self.onLogLine = onLogLine
      self.onPassthrough = onPassthrough
    }

    func process(_ chunk: ArraySlice<UInt8>) {
      var index = chunk.startIndex
      let end = chunk.endIndex

      while index < end {
        if passingThroughOslog {
          if let nlIndex = chunk[index..<end].firstIndex(of: Self.newline) {
            onPassthrough(chunk[index...nlIndex])
            passingThroughOslog = false
            index = chunk.index(after: nlIndex)
          } else {
            onPassthrough(chunk[index..<end])
            return
          }
          continue
        }

        if let nlIndex = chunk[index..<end].firstIndex(of: Self.newline) {
          buffer.append(contentsOf: chunk[index...nlIndex])
          emitCompleteLine()
          index = chunk.index(after: nlIndex)
        } else {
          buffer.append(contentsOf: chunk[index..<end])
          index = end
          handlePendingBuffer()
        }
      }
    }

    func flush() {
      guard !buffer.isEmpty else { return }
      if filterOslog, let oslogIndex = Self.findOslogPrefix(in: buffer) {
        if oslogIndex > 0 {
          emitLogBytes(buffer[0..<oslogIndex])
        }
        onPassthrough(buffer[oslogIndex..<buffer.count])
      } else {
        emitLogBytes(buffer[...])
      }
      buffer.removeAll(keepingCapacity: false)
      passingThroughOslog = false
    }

    private func emitCompleteLine() {
      if filterOslog, let oslogIndex = Self.findOslogPrefix(in: buffer) {
        if oslogIndex > 0 {
          emitLogBytes(buffer[0..<oslogIndex])
        }
        onPassthrough(buffer[oslogIndex..<buffer.count])
      } else {
        emitLogBytes(buffer[...])
      }
      buffer.removeAll(keepingCapacity: true)
    }

    private func handlePendingBuffer() {
      if filterOslog, let oslogIndex = Self.findOslogPrefix(in: buffer) {
        if oslogIndex > 0 {
          emitLogBytes(buffer[0..<oslogIndex])
        }
        onPassthrough(buffer[oslogIndex..<buffer.count])
        buffer.removeAll(keepingCapacity: true)
        passingThroughOslog = true
        return
      }

      guard buffer.count >= Self.maxBufferedLineBytes else { return }

      var splitIndex = buffer.count
      if filterOslog {
        splitIndex -= Self.trailingOslogPrefixMatchLength(in: buffer)
      }
      splitIndex = Self.trimIncompleteTrailingUtf8(in: buffer, count: splitIndex)
      if splitIndex == 0 {
        splitIndex = buffer.count
      }

      emitLogBytes(buffer[0..<splitIndex])
      buffer.removeFirst(splitIndex)
    }

    private func emitLogBytes(_ bytes: ArraySlice<UInt8>) {
      let decoded = String(decoding: bytes, as: UTF8.self)
      let trimmed = decoded.trimmingCharacters(in: .newlines)
      if !trimmed.isEmpty {
        onLogLine(trimmed)
      }
    }

    private static func findOslogPrefix(in bytes: [UInt8]) -> Int? {
      let prefix = oslogPrefix
      let prefixCount = prefix.count
      guard bytes.count >= prefixCount else { return nil }
      let limit = bytes.count - prefixCount
      var i = 0
      while i <= limit {
        if bytes[i] == prefix[0]
          && bytes[i + 1] == prefix[1]
          && bytes[i + 2] == prefix[2]
          && bytes[i + 3] == prefix[3]
          && bytes[i + 4] == prefix[4]
          && bytes[i + 5] == prefix[5]
        {
          return i
        }
        i += 1
      }
      return nil
    }

    private static func trailingOslogPrefixMatchLength(in bytes: [UInt8]) -> Int {
      let prefix = oslogPrefix
      let maxLen = min(prefix.count - 1, bytes.count)
      if maxLen <= 0 { return 0 }
      for len in stride(from: maxLen, through: 1, by: -1) {
        let start = bytes.count - len
        var matched = true
        for j in 0..<len {
          if bytes[start + j] != prefix[j] {
            matched = false
            break
          }
        }
        if matched {
          return len
        }
      }
      return 0
    }

    private static func trimIncompleteTrailingUtf8(in bytes: [UInt8], count: Int) -> Int {
      guard count > 0 else { return 0 }
      var i = count - 1
      let minIndex = max(0, count - 4)
      while i >= minIndex {
        let b = bytes[i]
        if (b & 0x80) == 0 {
          return count
        }
        if (b & 0xC0) != 0x80 {
          let expectedLen: Int
          if (b & 0xE0) == 0xC0 {
            expectedLen = 2
          } else if (b & 0xF0) == 0xE0 {
            expectedLen = 3
          } else if (b & 0xF8) == 0xF0 {
            expectedLen = 4
          } else {
            return count
          }
          return (count - i) < expectedLen ? i : count
        }
        i -= 1
      }
      return count
    }
  }
}

/// Wrapper class for os_log function
public class Logger {
  private static var _enabled = false
  public static var enabled: Bool {
    get {
      #if DEBUG
      return true
      #else
      return _enabled
      #endif
    }
    set {
      Logger._enabled = newValue
    }
  }

  static func log(_ items: [Any], category: String, type: OSLogType) {
    if Logger.enabled {
      var message = ""
      let last = items.count - 1
      for (index, item) in items.enumerated() {
        message += "\(item)"
        if index != last {
          message += " "
        }
      }

      let log = OSLog(subsystem: Bundle.main.bundleIdentifier ?? "-", category: category)
      os_log("%{public}@", log: log, type: type, String(message.prefix(4068)))
    }
  }

  public static func debug(_ items: Any..., category: String = "app") {
    #if DEBUG
    Logger.log(items, category: category, type: OSLogType.default)
    #else
    Logger.log(items, category: category, type: OSLogType.debug)
    #endif
  }

  public static func info(_ items: Any..., category: String = "app") {
    #if DEBUG
    Logger.log(items, category: category, type: OSLogType.default)
    #else
    Logger.log(items, category: category, type: OSLogType.info)
    #endif
  }

  public static func error(_ items: Any..., category: String = "app") {
    Logger.log(items, category: category, type: OSLogType.error)
  }
}

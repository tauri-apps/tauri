// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import { spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync
} from 'node:fs'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

// Compile a consumer of the built package instead of resolving the TS sources.
const dist = fileURLToPath(new URL('../dist/', import.meta.url))
if (
  !['package.json', 'index.d.ts', 'index.js', 'index.cjs'].every((file) =>
    existsSync(join(dist, file))
  )
) {
  console.error(
    'Built API package not found in dist. Run pnpm build in packages/api before pnpm ts:check:dist.'
  )
  process.exit(1)
}
console.log(
  'Checking the existing API dist; rerun pnpm build after any source changes.'
)

const require = createRequire(import.meta.url)
const tsc = require.resolve('typescript/bin/tsc')
const tscTimeoutMs = 60_000
const temp = mkdtempSync(join(tmpdir(), 'tauri-api-types-'))

try {
  const scope = join(temp, 'node_modules', '@tauri-apps')
  mkdirSync(scope, { recursive: true })
  symlinkSync(dist, join(scope, 'api'), 'junction')
  writeFileSync(join(temp, 'package.json'), JSON.stringify({ type: 'module' }))
  writeFileSync(
    join(temp, 'index.ts'),
    `
    import { app, core, dpi, event, image, menu, mocks, path, tray, webview,
      webviewWindow, window } from '@tauri-apps/api'
    // All documented API subpaths; nested menu implementation modules are not
    // separate public API entrypoints.
    import { getName } from '@tauri-apps/api/app'
    import { invoke } from '@tauri-apps/api/core'
    import { LogicalPosition } from '@tauri-apps/api/dpi'
    import { listen } from '@tauri-apps/api/event'
    import { Image } from '@tauri-apps/api/image'
    import { Menu } from '@tauri-apps/api/menu'
    import { mockIPC } from '@tauri-apps/api/mocks'
    import { join } from '@tauri-apps/api/path'
    import { TrayIcon } from '@tauri-apps/api/tray'
    import { Webview } from '@tauri-apps/api/webview'
    import { WebviewWindow } from '@tauri-apps/api/webviewWindow'
    import { Window } from '@tauri-apps/api/window'

    type IsAny<T> = 0 extends (1 & T) ? true : false
    type Assert<T extends false> = T
    export type Resolved = [
      Assert<IsAny<typeof app>>, Assert<IsAny<typeof core>>,
      Assert<IsAny<typeof dpi>>, Assert<IsAny<typeof event>>,
      Assert<IsAny<typeof image>>, Assert<IsAny<typeof menu>>,
      Assert<IsAny<typeof mocks>>, Assert<IsAny<typeof path>>,
      Assert<IsAny<typeof tray>>, Assert<IsAny<typeof webview>>,
      Assert<IsAny<typeof webviewWindow>>, Assert<IsAny<typeof window>>,
      Assert<IsAny<typeof getName>>, Assert<IsAny<typeof invoke>>,
      Assert<IsAny<typeof LogicalPosition>>, Assert<IsAny<typeof listen>>,
      Assert<IsAny<typeof Image>>, Assert<IsAny<typeof Menu.new>>,
      Assert<IsAny<typeof mockIPC>>, Assert<IsAny<typeof join>>,
      Assert<IsAny<typeof TrayIcon.new>>, Assert<IsAny<typeof Webview>>,
      Assert<IsAny<typeof WebviewWindow>>, Assert<IsAny<typeof Window>>
    ]
    // @ts-expect-error A namespace must not be assignable to a symbol.
    export const invalid: symbol = app
    `
  )
  for (const moduleResolution of ['node16', 'nodenext', 'bundler']) {
    for (const skipLibCheck of [true, false]) {
      const mode = `${moduleResolution}, skipLibCheck=${skipLibCheck}`
      console.log(mode)
      writeFileSync(
        join(temp, 'tsconfig.json'),
        JSON.stringify({
          compilerOptions: {
            target: 'es2022',
            module:
              moduleResolution === 'bundler' ? 'esnext' : moduleResolution,
            moduleResolution,
            strict: true,
            noEmit: true,
            skipLibCheck,
            lib: ['es2022', 'esnext.disposable', 'dom'],
            types: []
          },
          files: ['index.ts']
        })
      )
      const result = spawnSync(process.execPath, [tsc, '-p', temp], {
        stdio: 'inherit',
        timeout: tscTimeoutMs,
        killSignal: 'SIGKILL'
      })
      if (result.error) {
        throw new Error(
          result.error.code === 'ETIMEDOUT'
            ? `TypeScript timed out after ${tscTimeoutMs} ms (${mode})`
            : `TypeScript could not run (${mode})`,
          { cause: result.error }
        )
      }
      if (result.signal) {
        throw new Error(`TypeScript terminated by ${result.signal} (${mode})`)
      }
      if (result.status !== 0) process.exitCode = 1
    }
  }
} finally {
  rmSync(temp, { recursive: true, force: true })
}

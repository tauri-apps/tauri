// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import { tmpdir } from 'node:os'
import { resolve } from 'node:path'
import { spawnSync } from 'node:child_process'
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  writeFileSync,
  rmSync,
  renameSync
} from 'node:fs'
import { beforeAll, describe, expect, it } from 'vitest'

// Build CLI before tests, for local usage only.
// CI builds the CLI on different platforms and architectures
if (!process.env.CI) {
  beforeAll(() => {
    const cliDir = resolve(__dirname, '..')
    exec('pnpm', ['build:debug'], { cwd: cliDir })
  })
}

describe('[CLI] @tauri-apps/cli template', () => {
  it('preserves CLI usage errors with --env-file', () => {
    const result = spawnSync(process.execPath, [
      '--',
      resolve(__dirname, '../tauri.js'),
      'build',
      '--env-file',
      'ignored.env',
      '--unknown-option'
    ])
    expect(result.status).toBe(2)
  })

  it('keeps --env-file values out of the calling process', async () => {
    const cli = await import('../main.js')
    const cwd = process.cwd()
    const dir = mkdtempSync(resolve(tmpdir(), 'tauri-cli-'))
    const key = `TAURI_TEST_ENV_${process.pid}`
    try {
      process.chdir(dir)
      const project = process.cwd()
      writeFileSync('build.env', `${key}=from-file`)
      writeFileSync(
        'Cargo.toml',
        '[package]\nname="demo"\nversion="0.1.0"\n[[bin]]\nname="demo"\npath="main.rs"\n'
      )
      writeFileSync('main.rs', 'fn main() {}')
      writeFileSync(
        'tauri.conf.json',
        JSON.stringify({
          identifier: 'com.tauri.example',
          build: {
            beforeBuildCommand: `node -e "process.exit(process.env.${key} === 'from-file' ? 47 : 48)"`
          }
        })
      )
      await expect(
        cli.run(['build', '--env-file', 'build.env'])
      ).rejects.toThrow('exit code 47')
      expect(process.env[key]).toBeUndefined()
      expect(process.cwd()).toBe(project)
    } finally {
      process.chdir(cwd)
      rmSync(dir, { recursive: true, force: true })
    }
  })

  it('init a project and builds it', { timeout: 15 * 60 * 1000 }, async () => {
    const cwd = process.cwd()
    const fixturePath = resolve(__dirname, './fixtures/empty')
    const tauriFixturePath = resolve(fixturePath, 'src-tauri')
    const outPath = resolve(tauriFixturePath, 'target')
    const cacheOutPath = resolve(fixturePath, 'target')

    process.chdir(fixturePath)

    const outExists = existsSync(outPath)
    if (outExists) {
      if (existsSync(cacheOutPath)) {
        rmSync(cacheOutPath, { recursive: true, force: true })
      }
      renameSync(outPath, cacheOutPath)
    }

    const cli = await import('../main.js')

    await cli.run([
      'init',
      '-vv',
      '--directory',
      process.cwd(),
      '--force',
      '--tauri-path',
      resolve(__dirname, '../../..'),
      '--before-build-command',
      '',
      '--before-dev-command',
      '',
      '--ci'
    ])

    if (outExists) {
      renameSync(cacheOutPath, outPath)
    }

    process.chdir(tauriFixturePath)

    const manifestPath = resolve(tauriFixturePath, 'Cargo.toml')
    const manifestFile = readFileSync(manifestPath).toString()
    writeFileSync(manifestPath, `workspace = { }\n${manifestFile}`)

    const configPath = resolve(tauriFixturePath, 'tauri.conf.json')
    const config = readFileSync(configPath).toString()
    writeFileSync(configPath, config.replace('com.tauri.dev', 'com.tauri.test'))

    await cli.run(['build', '-vv'])
    process.chdir(cwd)
  })
})

function exec(
  bin: string,
  args?: string[],
  opts?: {
    cwd?: string
  }
) {
  process.platform === 'win32'
    ? spawnSync('cmd', ['/c', bin, ...(args ?? [])], { cwd: opts?.cwd })
    : spawnSync(bin, args, { cwd: opts?.cwd })
}

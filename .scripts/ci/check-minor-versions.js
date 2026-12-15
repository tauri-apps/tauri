#!/usr/bin/env node

// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import { execFileSync } from 'node:child_process'
import { resolve } from 'node:path'
import { readFileSync } from 'node:fs'
import config from '../../.changes/config.json' with { type: 'json' }

const root = resolve(import.meta.dirname, '../..')
const metadata = execFileSync(
  'cargo',
  ['metadata', '--no-deps', '--format-version', '1'],
  { cwd: root, encoding: 'utf8' }
)
const crates = new Map(
  JSON.parse(metadata).packages.map(({ name, version }) => [name, version])
)

const alignedPackages = [
  '@tauri-apps/api',
  'tauri-utils',
  'tauri-bundler',
  'tauri-runtime',
  'tauri-runtime-wry',
  'tauri-codegen',
  'tauri-macros',
  'tauri-plugin',
  'tauri-build',
  'tauri',
  '@tauri-apps/cli',
  'tauri-cli'
]

const groups = new Map()
for (const name of alignedPackages) {
  const pkg = config.packages[name]
  if (!pkg) throw new Error(`Missing Covector configuration for ${name}`)
  const version =
    pkg.manager === 'rust'
      ? crates.get(name)
      : JSON.parse(
          readFileSync(resolve(root, pkg.path, 'package.json'), 'utf8')
        ).version
  const match = /^(\d+\.\d+)\.\d+(?:[-+].+)?$/.exec(version)
  if (!match)
    throw new Error(`Missing or invalid version for ${name}: ${version}`)

  const minor = match[1]
  if (!groups.has(minor)) groups.set(minor, [])
  groups.get(minor).push(`${name} (${version})`)
}

for (const [minor, members] of groups) {
  console.log(`${minor}.x: ${members.join(', ')}`)
}
if (groups.size !== 1) {
  console.error(
    'The listed Tauri packages must share the same major and minor version.'
  )
  process.exit(1)
}

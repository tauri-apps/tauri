// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

import { expect, test } from './fixtures.js'

test.describe('Custom protocol: Range requests', () => {
  test('a range past the first byte starts at the requested offset', async ({
    main
  }) => {
    // CEF answers the range itself by skipping into the body the app's protocol
    // returned, here the whole file, since the `tauri` protocol ignores `Range`.
    const { whole, ranged } = await main.evaluate(async () => {
      const bytes = async (init?: RequestInit) =>
        Array.from(
          new Uint8Array(await (await fetch('style.css', init)).arrayBuffer())
        )
      return {
        whole: await bytes(),
        ranged: await bytes({ headers: { Range: 'bytes=10-' } })
      }
    })
    expect(whole.length).toBeGreaterThan(10)
    expect(ranged).toEqual(whole.slice(10))
  })
})

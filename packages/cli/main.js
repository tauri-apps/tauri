// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

const { run, logError, envFileVars } = require('./index')

module.exports.run = (args, binName) => {
  return new Promise((resolve, reject) => {
    // The native CLI runs on a worker thread. Apply file values only in a
    // dedicated process, never in the embedding application's environment.
    const vars = envFileVars(args)
    if (vars) {
      const child = require('child_process').fork(__filename, [], {
        execArgv: []
      })
      child.once('error', reject)
      child.once('message', (message) => reject(new Error(message)))
      child.once('exit', (code, signal) => {
        if (code === 0) {
          resolve(true)
        } else {
          reject(new Error(`Tauri CLI exited with ${signal || code}`))
        }
      })
      child.send({ args, binName, vars })
      return
    }

    run(args, binName, (error, res) => {
      if (error) {
        reject(error)
      } else {
        resolve(res)
      }
    })
  })
}

if (require.main === module) {
  const onDisconnect = () => process.exit(1)
  process.once('disconnect', onDisconnect)
  process.once('message', ({ args, binName, vars }) => {
    const done = (error) => {
      process.removeListener('disconnect', onDisconnect)
      if (error) {
        process.send(error.message)
        process.exitCode = 1
      }
      process.disconnect()
    }
    try {
      for (const [key, value] of vars) {
        process.env[key] = value
      }
      run(args, binName, done, true)
    } catch (error) {
      done(error)
    }
  })
}

module.exports.logError = logError

// Stage only Cargo's actual outputs, including when CARGO_TARGET_DIR is overridden.
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync } from 'node:fs'
import { join } from 'node:path'

const { TAURI_ENV_TARGET_TRIPLE: target, TAURI_ENV_DEBUG: debug } = process.env
if (!target?.includes('-windows-')) process.exit(0)

const cargo = ['build', '--locked', '--manifest-path', 'src-tauri/Cargo.toml',
  '-p', 'burmalda-cli', '--bin', 'burmalda', '-p', 'burmalda-ai-code', '--example', 'cli_path',
  '--message-format=json-render-diagnostics']
if (debug !== 'true') cargo.push('--release')
const host = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(/^host: (\S+)/m)?.[1]
if (target !== host) cargo.push('--target', target)
const output = execFileSync('cargo', cargo, {
  encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 16 * 1024 * 1024,
})
const artifacts = output.trim().split(/\r?\n/).map(line => JSON.parse(line))
const dir = 'src-tauri/target/nsis-cli'
mkdirSync(dir, { recursive: true })
for (const name of ['burmalda', 'cli_path']) {
  const file = artifacts.find(a => a.target?.name === name && a.executable)?.executable
  if (!file) throw new Error(`Missing ${name} executable`)
  copyFileSync(file, join(dir, `${name}.exe`))
}

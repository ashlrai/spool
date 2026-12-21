// The bridge always launches the sibling executable bundled with this build.
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('../../', import.meta.url))
const host = /^host: (\S+)/m.exec(execFileSync('rustc', ['-vV'], { encoding: 'utf8' }))[1]
const target = process.env.TAURI_ENV_TARGET_TRIPLE || host
const debug = process.argv.includes('--debug')
const dir = resolve(process.env.SPOOL_ENGINE_TARGET_DIR || join(root, 'target', 'desktop-engine'))
if (!/^[\w.-]+$/.test(target) || !target.includes('-')) throw new Error('Invalid target triple')
execFileSync('cargo', [
  'build', '--locked', '--bin', 'spool', '--target-dir', dir,
  ...(debug ? [] : ['--release']), ...(target === host ? [] : ['--target', target]),
], { cwd: root, stdio: 'inherit' })
const suffix = target.includes('windows') ? '.exe' : ''
const destination = join(root, 'desktop', 'src-tauri', 'binaries')
mkdirSync(destination, { recursive: true })
copyFileSync(
  join(dir, target === host ? '' : target, debug ? 'debug' : 'release', 'spool' + suffix),
  join(destination, 'spool-' + target + suffix),
)

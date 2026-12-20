// Typing echo under a flood, the JavaScript way: every PTY read with node-pty and parsed by its
// own @xterm/headless terminal, all on one Node main thread. Same workload as Loomfox's
// crates/loomfox-host/examples/echo_flood.rs: eight programs each print 32 MiB as fast as they
// can while a ninth shell is typed into. See ../README.md.
//
//   node echo-flood.js 5   # rounds
//
// Prints one CSV row per probe on stdout (side,round,probe,active_floods,echo_ms), and on stderr
// how long each round's floods took.
'use strict'

const os = require('os')
const { performance } = require('perf_hooks')
const pty = require('node-pty')
const { Terminal } = require('@xterm/headless')

const FLOODS = 8
const FLOOD = "yes 'compiling loomfox \x1b[32mok\x1b[0m \x1b[1mcrate\x1b[22m done' | head -c 33554432"
const SHELL = 'stty -echo; cat'
const GAP_MS = 20
// Loomfox's grid: 80x24 with 10,000 lines of scrollback.
const COLS = 80
const ROWS = 24
const SCROLLBACK = 10000

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))

function open(script) {
  const term = new Terminal({ cols: COLS, rows: ROWS, scrollback: SCROLLBACK, allowProposedApi: true })
  const proc = pty.spawn('/bin/sh', ['-c', script], {
    name: 'xterm-256color',
    cols: COLS,
    rows: ROWS,
    cwd: os.tmpdir(),
    env: { ...process.env, TERM: 'xterm-256color', COLORTERM: 'truecolor' }
  })
  const session = { term, proc, done: false, parsed: null }
  proc.onData((data) => term.write(data, () => session.parsed && session.parsed()))
  // Over once the program has exited and everything it printed before is parsed.
  proc.onExit(() => term.write('', () => { session.done = true }))
  return session
}

function screenHas(term, token) {
  const buffer = term.buffer.active
  for (let y = 0; y < term.rows; y++) {
    const line = buffer.getLine(buffer.baseY + y)
    if (line && line.translateToString(true).includes(token)) return true
  }
  return false
}

// Time from writing `token` and Enter into the shell to `token` being in its parsed grid.
function echo(shell, token) {
  return new Promise((resolve) => {
    const sent = performance.now()
    shell.parsed = () => {
      if (screenHas(shell.term, token)) {
        shell.parsed = null
        resolve(performance.now() - sent)
      }
    }
    shell.proc.write(`${token}\r`)
  })
}

async function main() {
  const rounds = Number(process.argv[2]) || 5
  const shell = open(SHELL)
  await sleep(300)
  console.log('side,round,probe,active_floods,echo_ms')
  for (let round = 0; round < rounds; round++) {
    const floods = Array.from({ length: FLOODS }, () => open(FLOOD))
    const started = performance.now()
    for (let probe = 0; ; probe++) {
      const active = floods.filter((flood) => !flood.done).length
      if (active === 0) break
      const ms = await echo(shell, `r${round}p${probe}z`)
      console.log(`js,${round},${probe},${active},${ms.toFixed(3)}`)
      await sleep(GAP_MS)
    }
    console.error(`round ${round}: floods done in ${((performance.now() - started) / 1000).toFixed(2)} s`)
    for (const flood of floods) flood.term.dispose()
    await sleep(1000)
  }
  shell.proc.kill()
  shell.term.dispose()
  process.exit(0)
}

main()

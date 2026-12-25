// What the per-tab checks share: a Hunt server of their own, the commands they compare it with, and the table they print.
import { spawn, execFileSync } from 'node:child_process';
import { appendFileSync, mkdtempSync, rmSync } from 'node:fs';
import { freemem, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

export const win = process.platform === 'win32';
export const sleep = ms => new Promise(r => setTimeout(r, ms));
export const sh = (file, ...args) => execFileSync(file, args, { stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1 << 26, timeout: 300_000, killSignal: 'SIGKILL' }).toString().trim();
/// Asks again until the answer is truthy
export async function until(what, ask, seconds = 60) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(500)) { const x = await ask(); if (x) return x; }
  throw new Error(`Waited ${seconds} s for ${what}`);
}

/// The time, free memory and what comes next, so that a run that stops shows where
export const next = what => console.log(`${new Date().toISOString().slice(11, 19)}  ${Math.round(freemem() / 1048576)} MB free  ${what}`);

const rows = [];
export const check = (what, hunt, theirs, tool, ok = String(hunt) === String(theirs)) => { rows.push([ok ? 'ok' : 'MISS', what, hunt, theirs, tool]); next(`${ok ? 'ok' : 'MISS'}: ${what}`); if (!ok) process.exitCode = 1; };
export const near = (what, hunt, theirs, tool, slack) => check(what, hunt == null ? 'nothing' : hunt.toFixed(1), theirs.toFixed(1), tool, hunt != null && Math.abs(hunt - theirs) <= slack);
export function report(title) {
  const table = [['', 'What', 'Hunt', 'Reference', 'From'], ['-', '-', '-', '-', '-'], ...rows].map(r => `| ${r.map(c => String(c).replaceAll('|', '\\|').replaceAll('\n', ' ')).join(' | ')} |`).join('\n');
  console.log(table);
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### ${title} on ${process.platform}\n\n${table}\n`);
}

/// Hunt with the files the build put beside it, as the app has them, not the repo's
export async function start(bin, port, env = {}) {
  const data = mkdtempSync(join(tmpdir(), 'hunt-data-'));
  const hunt = spawn(bin, ['serve'], { env: { ...process.env, HUNT_DATA: data, HUNT_PORT: String(port), HUNT_RES: dirname(bin), ...env } });
  hunt.stderr.on('data', d => process.stderr.write(d));
  const link = await new Promise((ok, no) => {
    let s = '';
    hunt.stdout.on('data', d => { s += d; const m = s.match(/http:\S+__auth\/\S+/); if (m) ok(m[0]); });
    hunt.on('exit', c => no(new Error(`hunt serve ended with ${c}: ${s}`)));
    setTimeout(() => no(new Error('hunt serve said nothing in 30 s')), 30000).unref();
  });
  const base = `http://127.0.0.1:${port}`;
  const cookie = (await fetch(link, { redirect: 'manual' })).headers.getSetCookie().map(c => c.split(';')[0]).join('; ');
  const headers = { cookie, origin: base, 'content-type': 'application/json' };
  const latest = {}; // what each source last said
  let term = null;
  const ws = new WebSocket(`ws://127.0.0.1:${port}/`, { headers });
  ws.onmessage = e => {
    const m = JSON.parse(e.data);
    if (m.type === 'source') latest[m.id] = m.data;
    if (m.type === 'term-out') {
      term.out += m.data;
      if (m.data.includes('\x1b[6n')) ws.send(JSON.stringify({ type: 'term-in', data: '\x1b[1;1R' })); // Windows asks where the cursor is, and waits
    }
    if (m.type === 'term-exit') term.exit = m;
  };
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
  return {
    link, latest,
    /// { status, body } of an action; never throws on a refusal
    async act(source, name, body = {}) {
      const r = await fetch(`${base}/api/sources/${source}/${name}`, { method: 'POST', headers, body: JSON.stringify(body) });
      return { status: r.status, body: await r.json().catch(() => null) };
    },
    /// a terminal inside Hunt: its text so far, how it ended, and a way to type
    terminal(source, params) {
      term = { out: '', exit: null, type: data => ws.send(JSON.stringify({ type: 'term-in', data })), close: () => ws.send(JSON.stringify({ type: 'term-close' })) };
      ws.send(JSON.stringify({ type: 'term-open', source, params, cols: 120, rows: 30 }));
      return term;
    },
    async stop() {
      ws.close();
      hunt.removeAllListeners('exit');
      const gone = new Promise(r => hunt.on('exit', r));
      hunt.kill();
      await gone;
      await sleep(300);
      rmSync(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
    },
  };
}

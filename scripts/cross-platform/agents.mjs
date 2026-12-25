// The Agents tab against the real Claude Code, Codex, OpenCode and Gemini CLI, started with a home of their own and no account. For CI only.
//   node scripts/cross-platform/agents.mjs <hunt binary> [folder for screenshots]
import { spawn, spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { check, report, sh, sleep, start, until, win } from './hunt.mjs';

if (!process.env.CI) throw new Error('This installs and starts coding agents: CI only');
const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
mkdirSync(shots, { recursive: true });
const dir = realpathSync.native(mkdtempSync(join(win ? process.env.RUNNER_TEMP : tmpdir(), 'hunt-agents-'))), home = join(dir, 'home'), tools = join(dir, 'tools');
const slashes = p => p.replaceAll('\\', '/');
const put = (f, v) => { mkdirSync(join(f, '..'), { recursive: true }); writeFileSync(f, typeof v === 'string' ? v : JSON.stringify(v)); };
const env = { HOME: home, USERPROFILE: home, DISABLE_AUTOUPDATER: '1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1' };
const AGENTS = [['claude', 'Claude Code'], ['codex', 'Codex'], ['opencode', 'opencode'], ['gemini', 'Gemini CLI']];

/// pid, parent and command line of every process, from the system's own tool
function processes() {
  if (!win) return sh('ps', '-eo', 'pid=,ppid=,args=').split('\n').map(l => l.trim().match(/^(\d+)\s+(\d+)\s+(.*)/)).filter(Boolean).map(m => ({ pid: +m[1], ppid: +m[2], line: m[3] }));
  return JSON.parse(sh('powershell', '-NoProfile', '-Command', 'Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,CommandLine,@{n="Born";e={$_.CreationDate.Ticks}} | ConvertTo-Json -Compress')).map(p => ({ pid: p.ProcessId, ppid: p.ParentProcessId, born: p.Born, line: p.CommandLine || p.Name }));
}
function tree(root) {
  const all = processes(), out = [root], born = new Map(all.map(p => [p.pid, p.born]));
  // Windows keeps the number of a parent that is gone and gives it to another: nothing is older than its parent
  for (const p of out) out.push(...all.filter(x => x.ppid === p && !out.includes(x.pid) && !(x.born < born.get(p))).map(x => x.pid));
  return out.sort((a, b) => a - b).join(' ');
}

// An MCP server for opencode, which ends when opencode closes its input, and a server that one starts and forgets. On Windows it opens two window programs
// too. Node ties the first to itself, so Windows closes that one when Node is ended; the second is on its own
const mcp = join(dir, 'mcp.mjs');
put(mcp, `import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000) // forgotten'], { stdio: 'ignore' });
${win ? `spawn('charmap.exe', { stdio: 'ignore' }); spawn('wscript.exe', ['//B', ${JSON.stringify(join(dir, 'wait.js'))}], { stdio: 'ignore', detached: true });` : ''}
createInterface({ input: process.stdin }).on('line', l => {
  const m = JSON.parse(l), result = m.method === 'initialize' ? { protocolVersion: m.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: 'check', version: '1' } } : m.method === 'tools/list' ? { tools: [] } : {};
  if (m.id != null) console.log(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }));
}).on('close', () => process.exit());
`);
if (win) put(join(dir, 'wait.js'), 'WScript.Sleep(3600000);');
put(join(home, '.config', 'opencode', 'opencode.json'), { mcp: { check: { type: 'local', command: ['node', mcp], enabled: true } } });

let hunt;
const mine = [];
try {
  spawnSync('npm', ['install', '--no-fund', '--no-audit', '--prefix', tools, '@anthropic-ai/claude-code', '@openai/codex', 'opencode-ai', '@google/gemini-cli'], { stdio: 'inherit', shell: win });
  put(join(home, '.claude.json'), { hasCompletedOnboarding: true, theme: 'dark' });
  const before = new Set(processes().map(p => p.pid));
  for (const [cmd] of AGENTS) {
    const project = join(dir, `${cmd}-project`);
    mkdirSync(project);
    sh('git', 'init', '-q', '-b', `work-on-${cmd}`, project);
    const file = join(tools, 'node_modules', '.bin', win ? `${cmd}.cmd` : cmd);
    const { CI, GITHUB_ACTIONS, XDG_CONFIG_HOME, ...own } = process.env; // with the first two Gemini CLI takes it that nobody is there and ends; the third is the runner's own home
    const opts = { cwd: project, env: { ...own, ...env }, stdio: 'ignore' };
    if (win) spawn('cmd', ['/c', `start "${cmd}" /min "${file}"`], { ...opts, windowsVerbatimArguments: true }); // a console window of its own
    else if (cmd === 'claude') sh('tmux', '-L', 'huntagents', 'new-session', '-d', '-s', 'a', '-x', '120', '-y', '40', '-c', project, 'env', `HOME=${home}`, file);
    else mine.push(spawn('script', ['-qfc', file, '/dev/null'], { ...opts, stdio: ['pipe', 'ignore', 'ignore'] }));
  }
  if (!win) { // programs only named like an agent: Kiro's desktop app, and Goose for the command line
    for (const f of ['kiro-app/kiro', 'bin/goose']) { mkdirSync(join(dir, f, '..'), { recursive: true }); copyFileSync(process.execPath, join(dir, f)); chmodSync(join(dir, f), 0o755); }
    put(join(dir, 'kiro-app', 'chrome_100_percent.pak'), '');
    const wait = ['-e', 'setInterval(() => {}, 1000)'];
    mine.push(spawn(join(dir, 'kiro-app', 'kiro'), wait), spawn(join(dir, 'bin', 'goose'), wait));
  }
  hunt = await start(bin, 4608, env);
  const agents = () => hunt.latest.coding?.agents ?? [];
  await until('every agent', () => agents().length >= AGENTS.length + !win, 60).catch(() => {});
  await sleep(4000);
  check('agents found', agents().map(a => a.agent).sort().join(', '), `Claude Code, Codex, Gemini CLI, ${win ? '' : 'Goose, '}opencode`, 'what was started');
  if (!win) check('the desktop app named like one runs, and is not among them', `${mine.some(m => m.spawnfile.endsWith('/kiro') && processes().some(q => q.pid === m.pid && q.line.includes('kiro')))}, ${agents().filter(a => a.agent === 'Kiro').length}`, 'true, 0', 'ps');
  const found = {};
  for (const [cmd, name] of AGENTS) {
    const a = found[cmd] = agents().find(x => x.agent === name);
    if (!a) { console.log(processes().filter(p => !before.has(p.pid))); continue; }
    const theirs = processes().find(p => p.pid === +a.pid);
    check(`${name}: its process`, theirs?.line.toLowerCase().includes(cmd) ?? false, true, `${win ? 'Win32_Process' : 'ps'}: ${theirs?.line}`);
    check(`${name}: folder`, a.cwd, slashes(join(dir, `${cmd}-project`)), 'where it was started');
    check(`${name}: branch`, a.branch, `work-on-${cmd}`, 'git init');
    let ours, theirTree; // they run git and such for a moment, so the two readings get a few tries
    for (let i = 0; i < 10; i++) { ours = (agents().find(x => x.pid === a.pid) ?? a).pids.map(Number).sort((x, y) => x - y).join(' '); theirTree = tree(+a.pid); if (ours === theirTree) break; await sleep(1000); }
    check(`${name}: what it started`, ours, theirTree, win ? 'Win32_Process' : 'ps');
    check(`${name}: memory, MB`, a.memMB > 5 ? 'measured' : a.memMB, 'measured', String(a.memMB));
    check(`${name}: where`, a.where.app ?? (a.where.detached ? 'detached' : 'not known'), !win && cmd === 'claude' ? 'tmux' : 'not known', 'how it was started');
  }
  check('agents that say what they do', agents().filter(a => a.state && a.agent !== 'Claude Code').length, 0, 'only Claude Code does');

  const c = found.claude;
  if (c) {
    const file = join(home, '.claude', 'sessions', `${c.pid}.json`);
    console.log('Claude Code wrote its own state:', existsSync(file) ? readFileSync(file, 'utf8') : 'no, it waits for an account');
    // its state in the file it keeps it in
    for (const [status, says] of [['waiting', 'needs-you'], ['busy', 'working'], ['idle', 'idle']]) {
      put(file, { pid: +c.pid, sessionId: '0f0e0d0c-1111-4222-8333-444455556666', cwd: join(dir, 'claude-project'), startedAt: c.startedAt, status, statusUpdatedAt: Date.now(), name: 'fix the login' });
      const now = await until(`the state ${says}`, () => agents().find(a => a.pid === c.pid && a.state?.status === says), 15).catch(() => null);
      check(`Claude Code: ${status}`, now ? `${now.state.status}, ${now.name}` : 'not seen', `${says}, fix the login`, 'its session file');
    }
  }

  // limits: a login that ran out, one the provider refuses, and Codex's own log
  const limit = async tool => { hunt.latest.limits = null; await hunt.act('limits', 'refresh'); return (await until('the limits', () => hunt.latest.limits, 40)).tools.find(t => t.tool === tool); };
  const login = expiresAt => put(join(home, '.claude', '.credentials.json'), { claudeAiOauth: { accessToken: 'not-a-token', subscriptionType: 'max', expiresAt } });
  login(1);
  check('limits, login that ran out', (await limit('Claude Code'))?.error, 'Login expired: open Claude Code to refresh it', 'its credentials file');
  login(Date.now() + 3600_000);
  check('limits, login the provider refuses', (await limit('Claude Code'))?.error, 'Signed out: run it once to sign in again', 'a made up token gets 401');
  const later = Math.round(Date.now() / 1000) + 7200;
  put(join(home, '.codex', 'auth.json'), {});
  put(join(home, '.codex', 'sessions', '2099', '01', '01', 'rollout-check.jsonl'), JSON.stringify({ payload: { rate_limits: { plan_type: 'plus', primary: { used_percent: 85, window_minutes: 300, resets_at: later }, secondary: { used_percent: 10, window_minutes: 10080, resets_at: later } } } }) + '\n');
  const x = await limit('Codex');
  check('limits, Codex', x?.limits.map(l => `${l.label} ${l.used}% ${l.resetsAt / 1000}`).join(', '), `5-hour 85% ${later}, Weekly 10% ${later}`, 'its session log');

  const p = await openPage(hunt.link, shots);
  for (let i = 0; i < 3; i++) await p.click('.ob-next', 1200);
  await p.click('#tabs [data-tab="home"]', 3000);
  check('Home counts them', await p.run(`document.querySelector('#homeView').innerText.replace(/\\s+/g, ' ').match(/(\\d+) agents/i)?.[1]`), agents().length, 'Agents tab');
  await p.picture('agents-home');
  await p.click('#tabs [data-tab="coding"]', 3000);
  const seen = await p.run(`document.querySelector('#codingView').innerText`) ?? '';
  check('the page lists them', ['fix the login', 'codex-project', 'opencode-project', 'gemini-project'].filter(n => !seen.includes(n)).join() || 'all', 'all', 'expected');
  if (win) check('it says what is not shown', await p.run(`(() => { const x = new XMLHttpRequest(); x.open('GET', '/js/views/coding.js', false); x.send(); return x.responseText.includes('Agents inside WSL aren'); })()`), true, 'this runner has WSL');
  check('no worktrees and no jump on it', await p.run(`document.querySelectorAll('#codingView [onclick*="worktrees"], #codingView [onclick*="coding.jump"]').length`), 0, 'expected');
  await p.click('#codingView .actions-trigger', 500);
  await p.picture('agents');
  check('script errors on it', p.errors.join(' ; ') || 'none', 'none', 'expected');
  await p.close();
  for (const name of ['focus', 'worktrees', 'worktreeRemove']) check(`${name} is refused`, (await hunt.act('coding', name, { pid: c?.pid, path: dir })).status, 404, 'not here yet');

  for (const [cmd, name] of AGENTS.slice(2)) {
    const a = agents().find(x => x.pid === found[cmd]?.pid);
    if (!a) continue;
    // every process of it by what the system shows it as, so that a number used again isn't mistaken for one
    const all = processes().filter(q => a.pids.includes(String(q.pid)));
    const left = () => { const now = processes(); return all.filter(p => now.some(q => q.pid === p.pid && q.line === p.line)); };
    console.log(`${name} runs`, all);
    check(`${name}: more than one process`, all.length > 1, true, 'expected');
    if (cmd === 'opencode') check(`${name}: its MCP server and what that started`, all.filter(q => /mcp\.mjs|forgotten/.test(q.line)).length, 2, 'its config');
    const windows = all.filter(q => win && /charmap|wscript/i.test(q.line));
    if (win && cmd === 'opencode') check(`${name}: window programs under it`, windows.length, 2, windows.map(p => p.line).join(' ; '));
    check(`${name}: stop with another start time`, `${(await hunt.act('coding', 'stop', { pid: a.pid, startedAt: 1000 })).status}, running: ${left().length}`, `404, running: ${all.length}`, 'the system');
    const r = await hunt.act('coding', 'stop', { pid: a.pid, startedAt: a.startedAt });
    check(`${name}: stop`, `${r.status} ${r.body?.error ?? ''}`.trim(), 200, 'expected');
    // Windows ends all but windows, which stay unless what started them takes them along. Linux asks the agent to stop, as a Mac does, and what its tools started may go on
    const stays = p => win ? windows.includes(p) : p.line.includes('forgotten');
    await until('its end', () => left().every(stays), 20).catch(() => {});
    if (win) await sleep(2000); // long enough for a window to go, if it were to
    const now = left();
    check(`${name}: left behind`, now.map(p => p.line).join(' ; ') || 'nothing', all.filter(stays).map(p => p.line).join(' ; ') || 'nothing', win ? 'Win32_Process; charmap may go' : 'ps; that one may stay or go', now.every(stays) && windows.every(p => p.line.includes('charmap') || now.includes(p)));
    for (const p of left()) try { process.kill(p.pid); } catch {}
    check(`${name}: and left the list`, await until('the list', () => !agents().some(x => x.pid === a.pid), 15).catch(() => false), true, 'expected');
  }
} catch (e) {
  check('the check itself', e.stack + (e.stderr ?? ''), 'no error', '');
} finally {
  const left = hunt?.latest.coding?.agents.flatMap(a => a.pids) ?? [];
  await hunt?.stop();
  for (const pid of left) try { process.kill(+pid); } catch {}
  for (const m of mine) m.kill();
  if (!win) spawnSync('tmux', ['-L', 'huntagents', 'kill-server']);
  report('Agents');
}
process.exit();

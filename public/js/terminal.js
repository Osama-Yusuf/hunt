// Dashboard globals: $, Terminal, currentSettings, esc, showToast.
// ── Sessions inside Hunt: xterm.js on a pty the server runs (tmux attach, ...) ──
const DETACH_KEYS = { tmux: 'Prefix + d', zellij: 'Ctrl+o d', screen: 'Ctrl+a d', herdr: 'Ctrl+b q' };
let term = null, termGen = 0, termSource, termEnd;
// Size the terminal to the modal, so the attached client gets the real grid.
function fitTerm() {
  const cell = term._core._renderService.dimensions.css.cell; // ponytail: private xterm 5.5 API, swap for @xterm/addon-fit if it breaks
  const box = $('termBox');
  const cols = Math.max(20, Math.floor((box.clientWidth - 16) / cell.width));
  const rows = Math.max(5, Math.floor((box.clientHeight - 16) / cell.height));
  if (cols !== term.cols || rows !== term.rows) term.resize(cols, rows);
}
// params: { mux, id, target? } as the sessions source lists them
// onEnd: called once, with the exit code, or null when the page closed it first
// source: which sources/ module turns params into a command (agents runs a step's command)
function openSession(params, title, source = 'sessions', onEnd) {
  if (source === 'sessions' && (currentSettings.tmuxOpen || 'hunt') === 'terminal') return openSessionInTerminal(params, title);
  if (!connection.isConnected()) { onEnd?.(null); return showToast('Not connected', 'warn'); }
  closeTerm();
  termSource = source;
  termEnd = onEnd;
  $('termTitle').textContent = title;
  $('termHint').innerHTML = `${DETACH_KEYS[params.mux] ? esc(DETACH_KEYS[params.mux]) + ' to detach, or ' : 'Close with '}<kbd>&#8984;.</kbd>`;
  $('termBox').innerHTML = '';
  $('termModal').style.display = 'flex';
  const styles = getComputedStyle(document.documentElement);
  const color = token => styles.getPropertyValue(token).trim();
  term = new Terminal({
    fontSize: 12, cursorBlink: true, scrollback: 0, macOptionIsMeta: true,
    // Nerd Fonts first, so prompt icons (powerlevel10k, starship) render when installed
    fontFamily: "'MesloLGS NF', 'MesloLGS Nerd Font', 'JetBrainsMono Nerd Font', 'Hack Nerd Font', 'FiraCode Nerd Font', 'Symbols Nerd Font Mono', Menlo, monospace",
    theme: { background: color('--bg-deep'), foreground: color('--text'), cursor: color('--accent'), selectionBackground: color('--accent'), selectionForeground: color('--on-accent') },
  });
  term.open($('termBox'));
  fitTerm();
  term.onData(data => connection.send({ type: 'term-in', data }));
  term.onResize(({ cols, rows }) => connection.send({ type: 'term-resize', cols, rows }));
  term.focus();
  connection.send({ type: 'term-open', gen: ++termGen, source, params, cols: term.cols, rows: term.rows });
}
// A server's tmux pane: session name plus "session:window.pane"
function attachTmux(session, target) {
  openSession({ mux: 'tmux', id: session, target: target.slice(session.length + 1) }, `tmux \u00B7 ${session}`);
}
window.addEventListener('resize', () => term && fitTerm());
function endTerm(code) {
  const done = termEnd;
  termEnd = null;
  done?.(code);
}
function closeTerm() {
  if ($('termModal').style.display === 'none') return;
  connection.send({ type: 'term-close' });
  term?.dispose(); term = null;
  $('termModal').style.display = 'none';
  endTerm(null);
}
function handleTermMessage(m) {
  if (!term || m.gen !== termGen) return;
  if (m.type === 'term-out') term.write(m.data);
  else if (m.type === 'term-exit') {
    endTerm(m.code ?? 1);
    if (m.reason === 'Detached') return closeTerm(); // detach key, like a real terminal
    if (m.reason === 'Ended') { // keep what it printed, say how it ended
      term.options.disableStdin = true;
      term.write(m.code ? `\r\n\x1b[31m● Stopped with exit code ${m.code}.\x1b[0m The output above says why. Close when you're done.\r\n`
        : '\r\n\x1b[32m● Done.\x1b[0m Close when you\'re ready.\r\n');
      if (termSource === 'machines' && m.code === 255) term.write('SSH may have the wrong user or key. Set "Connect as" or the SSH target in the machine’s Settings.\r\n');
      return;
    }
    term.dispose(); term = null;
    $('termBox').innerHTML = `<div class="term-status">${esc(m.reason)}</div>`;
  }
}

// The server ends a terminal with its connection, so say so instead of leaving it frozen
function handleTermLost() {
  if (!term || term.options.disableStdin) return;
  term.options.disableStdin = true;
  term.write('\r\n\x1b[31m● Hunt lost this terminal.\x1b[0m Close it and try again.\r\n');
  endTerm(1);
}

$('termClose').addEventListener('click', closeTerm);
// Fill the whole window (remembered); the terminal refits to the new size
function growTerm(on = !document.querySelector('.term-modal').classList.contains('max')) {
  document.querySelector('.term-modal').classList.toggle('max', on);
  $('termGrow').title = on ? 'Back to normal size  \u2318\u21E7\u21B5' : 'Fill the window  \u2318\u21E7\u21B5';
  try { localStorage.setItem('hunt:term-max', on ? '1' : ''); } catch {}
  requestAnimationFrame(() => term && fitTerm());
}
try { growTerm(localStorage.getItem('hunt:term-max') === '1'); } catch {}
$('termGrow').addEventListener('click', () => { growTerm(); term?.focus(); });
$('termModal').addEventListener('keydown', e => { if (e.metaKey && e.shiftKey && e.key === 'Enter') { e.preventDefault(); growTerm(); } }, true);
// Every key belongs to the session (Esc included, for vim); only ⌘. closes.
$('termModal').addEventListener('keydown', e => e.stopPropagation());
document.addEventListener('keydown', (e) => {
  if (e.metaKey && e.key === '.' && $('termModal').style.display !== 'none') { e.preventDefault(); e.stopImmediatePropagation(); closeTerm(); }
}, true);

async function openSessionInTerminal(params, title) {
  const res = await fetch('/api/sources/sessions/open-in-terminal', {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(params),
  }).catch(() => null);
  showToast(res?.ok ? `Opened ${title} in Terminal` : 'Could not open the session', res?.ok ? 'success' : 'warn');
}

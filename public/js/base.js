// Shared dashboard primitives. Load after the page markup and before other scripts.
const $ = id => document.getElementById(id);
const tableBody = $('tableBody');
const countEl = $('count');
const emptyStateEl = $('emptyState');
const searchInput = $('searchInput');
const runtimeFilter = $('runtimeFilter');
const clearBtn = $('clearBtn');
const resultInfo = $('resultInfo');
const runtimePills = $('runtimePills');

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}
/** A value as an argument in an inline handler. esc alone isn't enough there: the browser turns &#39; back into a quote before running it */
function js(v) { return esc(JSON.stringify(String(v))); }

// ── Toast ─────────────────────────────────────────────────────────
// key: reuse one toast instead of stacking (e.g. rapid auto-saves)
function showToast(msg, type = 'success', key) {
  let t = key && document.querySelector(`.toast[data-key="${key}"]`);
  if (!t) {
    t = document.createElement('div');
    if (key) t.dataset.key = key;
    document.body.appendChild(t);
  }
  t.className = `toast toast-${type}`;
  t.textContent = msg;
  clearTimeout(t._timer);
  t._timer = setTimeout(() => t.remove(), 2500);
}

async function putSettings(patch) {
  try {
    const response = await fetch('/api/settings', {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(patch),
    });
    return response.ok;
  } catch {
    return false;
  }
}

let currentSettings = {};
let editors = [];
function editorName() {
  return editors.includes(currentSettings.editor) ? currentSettings.editor : (editors[0] || 'editor');
}

let activeMenuId = null, menuCloseTimer;

const menuBackdrop = $('menuBackdrop');
const floatingMenu = $('floatingMenu');

function closeAllMenus() {
  clearTimeout(menuCloseTimer);
  floatingMenu.classList.remove('open');
  floatingMenu.innerHTML = '';
  document.querySelectorAll('.export-menu').forEach(m => m.classList.remove('open'));
  menuBackdrop.classList.remove('open');
  document.querySelectorAll('.actions-trigger.open').forEach(b => b.classList.remove('open'));
  activeMenuId = null;
}

// The suffix includes its leading space so views can preserve their exact markup.
function viewIcon(paths, size = 16, suffix = '', strokeWidth = 2) {
  return `<svg width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${strokeWidth}" stroke-linecap="round" stroke-linejoin="round"${suffix}>${paths}</svg>`;
}

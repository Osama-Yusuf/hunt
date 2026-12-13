// The server supplies both preferences on <html>. Resolve System before loading CSS.
const systemLight = matchMedia('(prefers-color-scheme: light)');
let preferredTheme = document.documentElement.getAttribute('data-theme') || 'dark';

function applyAppearance(theme, palette) {
  palette = palette === 'clay' ? 'clay' : 'hunt';
  const preferenceChanged = preferredTheme !== theme;
  preferredTheme = theme;
  const root = document.documentElement;
  const effective = theme === 'system' ? (systemLight.matches ? 'light' : 'dark') : theme;
  if (root.getAttribute('data-theme') === effective && root.getAttribute('data-palette') === palette) {
    if (preferenceChanged) document.dispatchEvent(new Event('devdock:theme'));
    return;
  }
  root.classList.add('theme-switching');
  root.setAttribute('data-theme', effective);
  root.setAttribute('data-palette', palette);
  void root.offsetWidth;
  requestAnimationFrame(() => requestAnimationFrame(() => root.classList.remove('theme-switching')));
  document.dispatchEvent(new Event('devdock:theme'));
}

function applySystemAppearance() {
  applyAppearance(preferredTheme, document.documentElement.getAttribute('data-palette') || 'hunt');
}
applySystemAppearance();
systemLight.addEventListener?.('change', applySystemAppearance);

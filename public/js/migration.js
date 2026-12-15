const HuntMigration = {
  previousAgentBinary: 'devdock-agent',
  previousJobPrefix: 'dev.devdock.',
  isAgentSession: name => /^(hunt|devdock)-agent-/.test(name),
};

// TODO: Remove the previous-name bridges after the next release.
// Move dashboard preferences before either the dashboard or History reads them.
// Retain a conflicting legacy value, including when the destination write fails.
function migrateStorage(storage) {
  const keys = Array.from({ length: storage.length }, (_, i) => storage.key(i));
  for (const key of keys) {
    if (!key?.startsWith('devdock:')) continue;
    let dest = 'hunt:' + key.slice('devdock:'.length);
    const value = storage.getItem(key);
    if (storage.getItem(dest) !== null && storage.getItem(dest) !== value) {
      // Keep each conflicting value outside the migrated preference namespace.
      const backup = 'hunt-migration:conflict:' + key.slice('devdock:'.length);
      dest = backup;
      for (let i = 2; storage.getItem(dest) !== null && storage.getItem(dest) !== value; i++) {
        dest = backup + ':' + i;
      }
    }
    if (storage.getItem(dest) === null) storage.setItem(dest, value);
    if (storage.getItem(dest) === value) storage.removeItem(key);
  }
}

if (typeof module !== 'undefined') module.exports = Object.assign(migrateStorage, HuntMigration);
else {
  // Migration compatibility for the native menu still running after a bundle swap.
  // TODO: Remove the previous callback after the next release.
  if (typeof window !== 'undefined') {
    if (window.__DEVDOCK_APP__) window.__HUNT_APP__ = true;
    window.devdockCommand = cmd => window.huntCommand?.(cmd);
  }
  try { if (typeof localStorage !== 'undefined') migrateStorage(localStorage); } catch (e) { console.warn('Could not migrate dashboard preferences', e); }
}

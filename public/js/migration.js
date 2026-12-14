// Move dashboard preferences before either the dashboard or History reads them.
// Retain a conflicting legacy value, including when the destination write fails.
function migrateStorage(storage) {
  const keys = Array.from({ length: storage.length }, (_, i) => storage.key(i));
  for (const key of keys) {
    if (!key?.startsWith('devdock:')) continue;
    const dest = 'hunt:' + key.slice('devdock:'.length);
    const value = storage.getItem(key);
    if (storage.getItem(dest) === null) storage.setItem(dest, value);
    if (storage.getItem(dest) === value) storage.removeItem(key);
  }
}

if (typeof module !== 'undefined') module.exports = migrateStorage;
else {
  try { migrateStorage(localStorage); } catch (e) { console.warn('Could not migrate dashboard preferences', e); }
}

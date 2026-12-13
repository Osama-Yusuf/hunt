export const EPOCH = Date.UTC(2026, 11, 7, 12);
export function fixedSeed(key, value) {
  if (typeof value === 'string') return value.replaceAll('/HOME', '/Users/demo');
  if (['start', 'finishedAt'].includes(key) && Math.abs(value * 1000 - 4e12) < 1e11)
    return (value * 1000 - 4e12 + EPOCH) / 1000;
  if (typeof value === 'number' && Math.abs(value - 4e12) < 1e11) return value - 4e12 + EPOCH;
  return value;
}

export function freezeDemo(seed, epoch, home) {
  if (!DevDock.sourceData.storage?.demo || !DevDock.sourceData.k8s?.demo || currentSettings.home !== home)
    throw Error('Expected the isolated Hunt demo');
  ws.onmessage = null;
  const RealDate = Date;
  window.Date = class extends RealDate {
    constructor(...values) { super(...(values.length ? values : [epoch])); }
    static now() { return epoch; }
  };
  // Source actions such as Storage tree/clean still come from the demo server.
  const json = Response.prototype.json;
  Response.prototype.json = async function () {
    const body = await json.call(this);
    if (body && this.url.endsWith('/api/sources/k8s/fetch')) body.at = epoch;
    return JSON.parse(JSON.stringify(body).replaceAll(home, '/Users/demo'));
  };
  currentSettings.home = '/Users/demo';
  DevDock.applyTabs([]);
  const ports = seed.ports.map(p => {
    const def = allPorts.find(row => row.pid === p.pid && row.port === p.port);
    if (!def) throw Error('Seed and demo binary disagree on port ' + p.port);
    return { ...p, runtimeName: def.runtimeName, runtimeColor: def.runtimeColor, runtimeIcon: def.runtimeIcon, health: p._health };
  });
  handlePortsData({ ports, transient: seed.transient }, false);
  for (const id of ['home', 'sessions', 'coding', 'machines', 'containers', 'apps', 'storage', 'jobs']) {
    handleSourceData({ id, data: { ...DevDock.sourceData[id], ...seed[id] } });
  }
  applyAppearance('dark', 'hunt');
  document.querySelectorAll('.toast').forEach(el => el.remove());
}

// The Kubernetes side of Containers against kubectl, with a kubeconfig and a cluster of its own. For CI only.
// Linux: a kind cluster. Windows' runner can't run Linux containers, so there it is a real API server with no nodes:
// everything but a running pod and its logs.
//   node scripts/cross-platform/kubernetes.mjs <hunt binary> [folder for screenshots]
import { spawn } from 'node:child_process';
import { createHash, generateKeyPairSync } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';
import { openPage } from './browser.mjs';
import { check, report, sh, sleep, start, until, win } from './hunt.mjs';

if (!process.env.CI) throw new Error('This makes and deletes a cluster: CI only');
const [bin, shots = 'shots'] = process.argv.slice(2).map(p => resolve(p));
mkdirSync(shots, { recursive: true });
const dir = mkdtempSync(join(tmpdir(), 'hunt-kube-')), main = join(dir, 'config'), other = join(dir, 'other');
const CLUSTER = 'hunt-check', mine = [];
const env = { KUBECONFIG: [main, other].join(delimiter) };
Object.assign(process.env, env);
const ctx = win ? CLUSTER : `kind-${CLUSTER}`;
const kubectl = (...a) => sh('kubectl', '--context', ctx, ...a);
const config = (name, server, token) => JSON.stringify({ apiVersion: 'v1', kind: 'Config', 'current-context': name, clusters: [{ name, cluster: { server, 'insecure-skip-tls-verify': true } }],
  users: [{ name, user: { token } }], contexts: [{ name, context: { cluster: name, user: name } }] });

async function apiServer() {
  const url = 'https://github.com/kubernetes-sigs/controller-tools/releases/download/envtest-v1.38.0/envtest-v1.38.0-windows-amd64.tar.gz';
  const pack = Buffer.from(await (await fetch(url)).arrayBuffer());
  const want = '2bbdfe22722ffff1486ec1daca1420f9058ec5352ffffea8d4ea802c11389a4b565d63b72760113560d7865359239e0e5246d1e0d62e86122e13ebe08040235d';
  if (createHash('sha512').update(pack).digest('hex') !== want) throw new Error('envtest is not the file it was');
  writeFileSync(join(dir, 'envtest.tar.gz'), pack);
  sh('C:\\Windows\\System32\\tar.exe', '-xzf', join(dir, 'envtest.tar.gz'), '-C', dir);
  const bins = join(dir, 'controller-tools', 'envtest'), token = createHash('sha256').update(String(Math.random())).digest('hex');
  const { publicKey, privateKey } = generateKeyPairSync('rsa', { modulusLength: 2048, publicKeyEncoding: { type: 'spki', format: 'pem' }, privateKeyEncoding: { type: 'pkcs1', format: 'pem' } });
  writeFileSync(join(dir, 'sa.pub'), publicKey);
  writeFileSync(join(dir, 'sa.private'), privateKey);
  writeFileSync(join(dir, 'tokens.csv'), `${token},check,check,"system:masters"\n`);
  const run = (name, ...a) => { const c = spawn(join(bins, name), a, { stdio: 'ignore' }); mine.push(c); return c; };
  run('etcd.exe', '--data-dir', join(dir, 'etcd'), '--listen-client-urls=http://127.0.0.1:23790', '--advertise-client-urls=http://127.0.0.1:23790', '--listen-peer-urls=http://127.0.0.1:23800');
  await sleep(2000);
  run('kube-apiserver.exe', '--etcd-servers=http://127.0.0.1:23790', `--cert-dir=${join(dir, 'certs')}`, '--bind-address=127.0.0.1', '--secure-port=6450', '--service-cluster-ip-range=10.0.0.0/24',
    '--service-account-issuer=https://kubernetes.default.svc', `--service-account-key-file=${join(dir, 'sa.pub')}`, `--service-account-signing-key-file=${join(dir, 'sa.private')}`,
    '--authorization-mode=AlwaysAllow', `--token-auth-file=${join(dir, 'tokens.csv')}`, '--disable-admission-plugins=ServiceAccount');
  writeFileSync(main, config(CLUSTER, 'https://127.0.0.1:6450', token));
}

const POD = { containers: [{ name: 'main', image: 'busybox:1.37', command: ['sh', '-c', 'i=0; while :; do echo line-$i; i=$((i+1)); sleep 1; done'] }] };
const work = (kind, name, spec, apiVersion = 'apps/v1') => ({ apiVersion, kind, metadata: { name, namespace: 'shop' }, spec });
const app = name => ({ selector: { matchLabels: { app: name } }, template: { metadata: { labels: { app: name } }, spec: POD } });
const OBJECTS = [
  { apiVersion: 'v1', kind: 'Namespace', metadata: { name: 'shop' } },
  work('Deployment', 'web', { replicas: 2, ...app('web') }),
  work('StatefulSet', 'db', { serviceName: 'db', ...app('db') }),
  work('DaemonSet', 'agent', app('agent')),
  work('Job', 'once', { template: { spec: { restartPolicy: 'Never', containers: [{ name: 'main', image: 'busybox:1.37', command: ['true'] }] } } }, 'batch/v1'),
  work('CronJob', 'nightly', { schedule: '0 3 * * *', jobTemplate: { spec: { template: { spec: { restartPolicy: 'Never', ...POD } } } } }, 'batch/v1'),
  work('Pod', 'crash', { containers: [{ name: 'main', image: 'busybox:1.37', command: ['sh', '-c', 'echo going down; exit 7'] }] }, 'v1'),
  // ends once, then stays up, so the log of its run before stays too
  work('Pod', 'second-try', { volumes: [{ name: 'd', emptyDir: {} }], containers: [{ name: 'main', image: 'busybox:1.37', volumeMounts: [{ name: 'd', mountPath: '/d' }], command: ['sh', '-c', '[ -e /d/ran ] && exec sleep 100000; touch /d/ran; echo first and last words; exit 7'] }] }, 'v1'),
  work('Service', 'web', { selector: { app: 'web' }, ports: [{ port: 80, targetPort: 8080 }] }, 'v1'),
  work('Ingress', 'web', { rules: [{ host: 'shop.test', http: { paths: [{ path: '/', pathType: 'Prefix', backend: { service: { name: 'web', port: { number: 80 } } } }] } }] }, 'networking.k8s.io/v1'),
  { apiVersion: 'v1', kind: 'ConfigMap', metadata: { name: 'settings', namespace: 'shop' }, data: { a: '1', b: '2' } },
  { apiVersion: 'v1', kind: 'Secret', metadata: { name: 'login', namespace: 'shop' }, stringData: { password: 'hunter2-never-shown' } },
];

let hunt;
try {
  if (win) await apiServer(); else sh('kind', 'create', 'cluster', '--name', CLUSTER, '--kubeconfig', main, '--wait', '180s');
  writeFileSync(other, config('nowhere', 'https://127.0.0.1:1', 'none')); // a second file: KUBECONFIG is a list
  await until('the API server', () => { try { return kubectl('get', 'namespace', 'default', '-o', 'name'); } catch {} }, 120);
  const file = join(dir, 'objects.json');
  writeFileSync(file, JSON.stringify({ apiVersion: 'v1', kind: 'List', items: OBJECTS }));
  kubectl('apply', '-f', file);
  if (!win) {
    kubectl('-n', 'shop', 'rollout', 'status', 'deployment/web', '--timeout=180s');
    kubectl('-n', 'shop', 'wait', '--for=condition=complete', 'job/once', '--timeout=120s');
    for (const p of ['crash', 'second-try']) await until(`${p} to have restarted`, () => +kubectl('-n', 'shop', 'get', 'pod', p, '-o', 'jsonpath={.status.containerStatuses[0].restartCount}') > 0, 120);
  }
  const before = readFileSync(main, 'utf8') + readFileSync(other, 'utf8');

  hunt = await start(bin, 4607, env);
  const act = async (name, body) => (await hunt.act('k8s', name, body)).body;
  await act('probe');
  const known = await until('the contexts', () => hunt.latest.k8s);
  check('contexts, from both files', known.contexts.map(c => c.name).sort().join(' '), sh('kubectl', 'config', 'get-contexts', '-o', 'name').split(/\s+/).sort().join(' '), 'kubectl config get-contexts');
  const list = kind => act('fetch', { kind, context: ctx, namespace: 'shop', refresh: true });
  const names = s => s.split(/\s+/).filter(Boolean).map(n => n.split('/').pop()).sort().join(' ');
  for (const kind of ['pods', 'deployments', 'statefulsets', 'daemonsets', 'jobs', 'cronjobs', 'services', 'ingresses', 'configmaps', 'secrets', 'nodes']) {
    const r = await list(kind);
    const theirs = names(kubectl('-n', 'shop', 'get', kind, '-o', 'name')) || 'none';
    check(kind, r.fail?.title ?? (r.rows.map(x => x.name).sort().join(' ') || 'none'), theirs, `kubectl get ${kind}`);
    if (kind === 'pods') check('namespaces', r.namespaces?.join(' '), names(kubectl('get', 'namespaces', '-o', 'name')), 'kubectl get namespaces', r.namespaces?.slice().sort().join(' ') === names(kubectl('get', 'namespaces', '-o', 'name')));
  }
  // each pod's columns, as kubectl prints them; a crashing one changes between the two readings, so it gets a few tries
  let pods, theirs;
  for (let i = 0; i < 10; i++) {
    pods = (await list('pods')).rows.map(r => `${r.name} ${r.ready} ${r.phase} ${r.restarts}`).sort().join(', ');
    theirs = (kubectl('-n', 'shop', 'get', 'pods', '--no-headers') || '').split('\n').map(l => l.trim().split(/\s+/).slice(0, 4).join(' ')).sort().join(', ');
    if (pods === theirs) break;
    await sleep(2000);
  }
  check('ready, status and restarts of each pod', pods, theirs, 'kubectl get pods');
  if (!win) check('events, and the crash among them', (await list('events')).rows.some(e => e.object === 'Pod/crash'), true, 'kubectl get events');

  const see = (kind, name, view, more) => act('object', { context: ctx, namespace: 'shop', kind, name, view, ...more });
  const web = win ? '' : kubectl('-n', 'shop', 'get', 'pods', '-l', 'app=web', '-o', 'jsonpath={.items[0].metadata.name}'); // nothing makes a deployment's pods there
  const described = await see('configmaps', 'settings', 'describe');
  check('describe', described.text?.trim().replaceAll('\r', '') === kubectl('-n', 'shop', 'describe', 'configmaps', 'settings').replaceAll('\r', '') ? 'the same' : JSON.stringify(described), 'the same', 'kubectl describe');
  const secret = [await see('secrets', 'login', 'yaml'), await see('secrets', 'login', 'overview')].map(x => JSON.stringify(x));
  check('a secret keeps its value', secret.some(s => s.includes('hunter2') || s.includes(Buffer.from('hunter2-never-shown').toString('base64').slice(0, 20))) ? 'shown' : secret.every(s => s.includes('•••')) ? 'hidden' : secret.join(), 'hidden', 'expected');
  if (!win) {
    const logs = await see('pods', web, 'logs', { container: 'main' });
    check('logs', logs.text?.startsWith(kubectl('-n', 'shop', 'logs', web, '-c', 'main', '--tail=500').split('\n')[0]) && logs.text.includes('line-3'), true, 'kubectl logs');
    check('logs of the run before', (await see('pods', 'second-try', 'logs', { container: 'main', previous: true })).text?.trim(), 'first and last words', 'what it printed');
    const t = hunt.terminal('k8s', { kind: 'logs', context: ctx, namespace: 'shop', pod: web });
    const line = () => +[...t.out.matchAll(/line-(\d+)/g)].at(-1)?.[1];
    const first = await until('the first lines', () => line() || 0, 20);
    check('following logs in a terminal', await until('newer lines', () => line() > first, 20), true, 'expected');
  }

  check('a cluster that is off', (await act('fetch', { kind: 'pods', context: 'nowhere' })).fail?.title, "Can't reach nowhere", 'nothing listens there');
  const strange = (await act('fetch', { kind: 'pods', context: '--server=evil' }));
  check('a context that is not in the kubeconfig', strange.context === '--server=evil' ? 'used' : 'not used', 'not used', 'expected');
  check('a name with a flag in it', (await hunt.act('k8s', 'object', { context: ctx, namespace: 'shop', kind: 'pods', name: '--all', view: 'yaml' })).status, 400, 'expected');

  const p = await openPage(hunt.link, shots);
  for (let i = 0; i < 3; i++) await p.click('.ob-next', 1200);
  await p.click('#tabs [data-tab="containers"]', 3000);
  await p.click(`#containersView [onclick*="setMode('k8s')"]`, 6000);
  await p.run(`(() => { document.querySelector('[data-ssel="namespace"] .ssel-btn').click(); const i = document.querySelector('.ssel-pop input'); i.value = 'shop'; i.dispatchEvent(new Event('input', { bubbles: true })); i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()`);
  await sleep(5000);
  await p.picture('kubernetes');
  check('the page lists the pods', await p.run(`document.querySelector('#containersView').innerText.includes('crash')`), true, 'expected');
  await p.click('#containersView tr[data-kname="crash"] td:nth-child(2)', 6000);
  await p.picture('kubernetes-pod');
  check('a click opens one', await p.run(`document.querySelector('.k8s-detail')?.innerText.includes('crash') ?? false`), true, 'expected');
  const seen = await p.run(`document.querySelector('#containersView').innerText`);
  check('nothing on it that is not ready', /New cluster|OrbStack|\bMac\b|brew/.exec(seen)?.[0] ?? 'nothing', 'nothing', 'expected');
  check('script errors on it', p.errors.join(' ; ') || 'none', 'none', 'expected');
  await p.close();
  check('the kubeconfig', readFileSync(main, 'utf8') + readFileSync(other, 'utf8') === before ? 'untouched' : 'changed', 'untouched', 'its bytes before');
} catch (e) {
  check('the check itself', e.stack + (e.stderr ?? ''), 'no error', '');
} finally {
  await hunt?.stop();
  for (const c of mine.reverse()) c.kill();
  if (!win) try { sh('kind', 'delete', 'cluster', '--name', CLUSTER, '--kubeconfig', main); } catch {}
  report('Kubernetes');
}
process.exit();

"""UI smoke: tour every tab of the demo server in WKWebView and fail on errors, empty views or overflow."""
import argparse
import json
from pathlib import Path
import signal
import subprocess
import sys
import time

from memgate import build_probe, demo_server, redact, start_probe, wait_log

BUDGET_MS = 150_000  # shared readiness waits; the harness timeout below sits above it

# Collects uncaught errors, rejections and console.error, and counts in-flight fetches.
PRE = r"""window.__smokeErrors = [];
window.__smokePending = 0;
const smokeText = v => {
    try { return v instanceof Error ? `${v.name}: ${v.message}${v.stack ? '\n' + v.stack : ''}` : String(v); }
    catch { return '[unprintable]'; }
};
addEventListener('error', e => __smokeErrors.push('error: ' + (e.error ? smokeText(e.error) : e.message || e.target?.src || e.target?.href || e.target?.tagName || e.type)), true);
addEventListener('unhandledrejection', e => __smokeErrors.push('rejection: ' + smokeText(e.reason)));
const smokeConsole = console.error.bind(console);
console.error = (...a) => {
    try { __smokeErrors.push('console.error: ' + a.map(smokeText).join(' ')); } catch {}
    return smokeConsole(...a);
};
const smokeFetch = fetch.bind(window);
window.fetch = (...a) => {
    __smokePending++;
    return smokeFetch(...a).finally(() => __smokePending--);
};"""

# Returns the problem list as JSON; a thrown exception means the harness itself broke.
TOUR = (Path(__file__).with_name("tour.js").read_text() + r"""return await (async () => {
    const problems = [];
    // All readiness waits share one budget, so a run with hung tabs still reports in time.
    const budget = performance.now() + BUDGET_MS;
    const left = ms => Math.max(0, Math.min(ms, budget - performance.now()));
    // Ready once the tab's real content renders and no fetch has been in flight for 500ms.
    const settle = async (label, ready, what) => {
        await sleep(300);
        if (ready && !await until(ready, left(15000)))
            problems.push(`${label}: never rendered ${what} (stuck loading?)`);
        let quiet = performance.now();
        await until(() => __smokePending ? (quiet = performance.now(), false) : performance.now() - quiet >= 500, left(8000));
    };
    const shown = selector => () => document.querySelector(selector)?.getBoundingClientRect().width > 0;
    const errors = label => problems.push(...__smokeErrors.splice(0).map(e => `${label}: ${e}`));
    let width;
    // Computed overflow-x says whether a pane clips; an explicit overflow-x rule says it is meant
    // to scroll sideways, since overflow-y:auto alone also computes overflow-x as auto.
    const sideways = [];
    const scan = rules => {
        for (const rule of rules) {
            if (rule.selectorText && ['auto', 'scroll'].includes(rule.style?.overflowX)) sideways.push(rule.selectorText);
            if (rule.cssRules) scan(rule.cssRules);
        }
    };
    for (const sheet of document.styleSheets) {
        try { scan(sheet.cssRules); } catch {}
    }
    const scrollsSideways = node => ['auto', 'scroll'].includes(node.style.overflowX) ||
        sideways.some(selector => { try { return node.matches(selector); } catch { return false; } });
    const SKIP = 'skip';
    const next = node => {
        const pos = getComputedStyle(node).position;
        return pos === 'fixed' ? null : pos === 'absolute' ? node.offsetParent : node.parentElement;
    };
    const overflow = (label, roots) => {
        const memo = new Map();
        // The right edge that clips content laid out from this node, or SKIP inside sideways scrollers.
        const clip = node => {
            if (!node) return width;
            if (memo.has(node)) return memo.get(node);
            const style = getComputedStyle(node);
            let edge;
            if (style.overflowX === 'visible') edge = clip(next(node));
            else if (scrollsSideways(node) || style.textOverflow === 'ellipsis') edge = SKIP;
            else edge = Math.min(node.getBoundingClientRect().left + node.clientLeft + node.clientWidth, width);
            memo.set(node, edge);
            return edge;
        };
        for (const root of roots) for (const el of root.querySelectorAll('*')) {
            const r = el.getBoundingClientRect();
            if (!r.width || !r.height) continue;
            const style = getComputedStyle(el);
            // Invisible, moving or transformed boxes are mid-transition, not laid out wide.
            if (style.opacity === '0' || style.visibility === 'hidden' || style.transform !== 'none' ||
                el.getAnimations().length) continue;
            // Inline text and SVG internals are clipped on purpose; only the viewport bounds them.
            const inline = style.display === 'inline' || (el instanceof SVGElement && el.tagName !== 'svg');
            const right = inline ? width : clip(next(el));
            if (right !== SKIP && r.right > right + 1 && r.left < right) {
                const name = el.tagName.toLowerCase() + (el.id ? '#' + el.id : '') +
                    (typeof el.className === 'string' && el.className ? '.' + el.className.split(' ')[0] : '');
                problems.push(`${label}: ${name} overflows by ${Math.round(r.right - right)}px`);
                return;
            }
        }
    };
    const check = (label, tab) => {
        width = document.documentElement.clientWidth;
        const view = document.querySelector(`section[data-view~="${tab}"]`);
        if (!view || view.hidden || !view.innerText.trim()) problems.push(`${label}: view is empty`);
        if (document.documentElement.scrollWidth > width + 1)
            problems.push(`${label}: page scrolls sideways (${document.documentElement.scrollWidth} > ${width})`);
        const header = [...document.querySelectorAll('#viewStats, #viewTools, .filter-group')]
            .filter(el => el.getClientRects().length);
        overflow(label, [view, ...header].filter(Boolean));
    };
    const step = async (label, tab, action, ready, what) => {
        try { action(); } catch (e) { problems.push(`${label}: render threw: ${smokeText(e)}`); }
        await settle(label, ready, what);
        check(label, tab);
        errors(label);
    };
    // Dashboard initialization selects the saved tab after fetching settings.
    if (!await until(() => document.body.dataset.tab, 15000)) throw Error('dashboard never initialized');
    errors('startup');
    if (window.Onboarding?.isOpen()) problems.push('onboarding: opened in demo mode');
    // Onboarding: each step renders, then Skip closes it without changing the tabs.
    try {
        Onboarding.open({ onboarded: true, hiddenTabs: [] }); // as from Settings: Skip keeps every tab
        for (const title of ['Everything running', 'Pick your tabs', "You're set"]) {
            await sleep(400);
            if (!document.querySelector('#obTitle')?.textContent.startsWith(title)) problems.push(`onboarding: step "${title}" never rendered`);
            if (!title.startsWith('You')) document.querySelector('.ob-next').click();
        }
        document.querySelector('.ob-skip').click();
        if (!await until(() => !document.getElementById('onboarding'), 3000)) problems.push('onboarding: Skip did not close it');
    } catch (e) { problems.push(`onboarding: threw: ${smokeText(e)}`); }
    errors('onboarding');
    for (const tab of dashboardTabs()) {
        if (!READY[tab]) problems.push(`${tab}: no readiness selector in tour.js`);
        await step(tab, tab, () => setTab(tab), READY[tab] && shown(READY[tab]), READY[tab]);
    }
    // Turning a tab off must leave the one on screen drawn (it once released it mid-render).
    await step('storage (Jobs off)', 'storage', () => { setTab('storage'); Hunt.applyTabs(['jobs']); },
               shown(READY.storage), READY.storage);
    Hunt.applyTabs([]);
    await step('machines', 'machines', () => { setTab('machines'); HuntViews.machines.open(DEMO_MACHINE); },
               shown('.mtabs'), '.mtabs');
    let keys = [];
    try { keys = machineTabs(); } catch (e) { problems.push(`machines: ${e.message}`); }
    if (!keys.length) problems.push('machines: demo machine has no detail tabs');
    for (const key of keys) {
        const selected = `.mtabs [aria-selected="true"][onclick*="('${key}')"]`;
        await step(`machines/${key}`, 'machines', () => HuntViews.machines.tab(key),
                   () => document.querySelector(selected) && document.querySelector('.mpbody')?.childElementCount,
                   `${key} detail body`);
    }
    await step('home (return)', 'home', () => setTab('home'), shown(READY.home), READY.home);
    return JSON.stringify(problems);
})()""").replace("BUDGET_MS", str(BUDGET_MS))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--bin", type=Path, required=True)
    p.add_argument("--res", type=Path, default=Path("."))
    a = p.parse_args()
    started = time.monotonic()
    probe_bin = build_probe()
    with demo_server(a.bin, a.res) as (stack, server, url, log):
        # Budget plus 16 steps of 300ms settle and render-time slack.
        probe = start_probe(stack, probe_bin, url, TOUR, ["--seconds", "400"], log, PRE)
        line = wait_log(probe, log, r"^result .*\n", BUDGET_MS / 1000 + 120, "UI smoke")
        problems = json.loads(json.loads(line.split(" ", 1)[1])[0])
    elapsed = time.monotonic() - started
    if problems:
        print(f"UI smoke failed after {elapsed:.0f}s:")
        print(redact("\n".join(problems)))
        return 1
    print(f"UI smoke passed in {elapsed:.0f}s")
    return 0


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(2))
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        print("UI smoke harness error:", redact(str(exc)), file=sys.stderr)
        sys.exit(2)

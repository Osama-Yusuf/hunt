"""Local, paired release profiles using the memgate demo server and WKWebView."""
import argparse
from contextlib import contextmanager
import fcntl
import hashlib
from html.parser import HTMLParser
import json
import math
import os
from pathlib import Path
import shutil
import signal
from statistics import median
import subprocess
import sys
import tempfile

from memgate import app_name, build_probe, demo_server, growth_rate, start_probe, wait_log

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CACHE = ROOT / ".perfcheck"
TABS = ("home", "servers", "apps", "storage", "coding", "machines", "sessions", "containers")
# runs, warm-up seconds, sampled seconds per side/scenario
MIN_SLOPE_SECONDS = 600
PRESETS = {"quick": (1, 16, 16), "normal": (2, 24, 32), "long": (1, 32, 12 * 60)}
LIMITS = {"growth": (8, "MB"), "slope": (5, "MB/h"), "peak": (20, "MB"), "avg_cpu": (5, "pp")}
COLUMNS = {"start": "Start MB", "end": "End MB", "peak": "Peak MB", "growth": "Growth MB",
           "window": "Window s", "slope": "MB/h",
           "avg_cpu": "CPU avg %", "peak_cpu": "CPU peak %", "nodes": "DOM nodes"}


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def prepare(tree):
    subprocess.run(["sh", HERE / "build.sh", "prepare", tree], check=True)


def release_key(toolchain, env):
    settings = {k: v for k, v in env.items()
                if k.startswith(("CARGO_", "RUSTC", "RUSTUP_", "CC_", "CXX_", "CFLAGS_", "CXXFLAGS_"))
                or k in ("RUSTFLAGS", "CC", "CXX", "CFLAGS", "CXXFLAGS", "LDFLAGS", "SDKROOT",
                         "MACOSX_DEPLOYMENT_TARGET", "DEVELOPER_DIR")}
    return hashlib.sha256(toolchain + b"\0" + json.dumps(settings, sort_keys=True).encode()).hexdigest()[:16]


def release_binary(tree, target):
    output = subprocess.check_output(["sh", HERE / "build.sh", "release", tree, "--target-dir", target,
                                      "--message-format=json-render-diagnostics"], text=True)
    binaries = {Path(msg["executable"]) for msg in map(json.loads, output.splitlines())
                if msg["reason"] == "compiler-artifact"
                and "bin" in msg["target"]["kind"] and msg.get("executable")}
    if len(binaries) != 1:
        raise RuntimeError(f"expected one hunt executable from Cargo in {tree}, got {binaries}")
    binary = binaries.pop()
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise RuntimeError(f"Cargo reported an unusable executable: {binary}")
    return binary


@contextmanager
def builds(ref):
    commit = (git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}") if ref
              else git("merge-base", "HEAD", "origin/main"))
    print(f"Comparing {commit} (base) with the current working tree (head)", flush=True)
    CACHE.mkdir(exist_ok=True)
    with (CACHE / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("another perfcheck is active in this checkout") from None
        with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
            base = Path(tmp) / "base"
            git("worktree", "add", "--detach", str(base), commit)
            try:
                prepare(base)
                toolchain = subprocess.check_output(["rustc", "-vV"], cwd=base / "src-tauri")
                cache_bin = CACHE / commit / release_key(toolchain, os.environ) / "hunt"
                if not cache_bin.is_file():
                    base_bin = release_binary(base, CACHE / "base-target")
                    cache_bin.parent.mkdir(parents=True, exist_ok=True)
                    staged = shutil.copy2(base_bin, Path(tmp) / "hunt")
                    os.replace(staged, cache_bin)
                else:
                    print("Using cached base release", flush=True)
                prepare(ROOT)
                head_bin = release_binary(ROOT, ROOT / "src-tauri/target")
                probe = build_probe()
                yield {"base": (cache_bin, base), "head": (head_bin, ROOT)}, probe
            finally:
                # The checkout is ours. npm and cargo generated ignored build resources in it.
                git("worktree", "remove", "--force", str(base))


class TabParser(HTMLParser):
    def __init__(self):
        super().__init__()
        self.tabs = set()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "button" and attrs.get("role") == "tab" and "data-tab" in attrs:
            self.tabs.add(attrs["data-tab"])


def available(tree):
    parser = TabParser()
    parser.feed((tree / "public/index.html").read_text())
    if not parser.tabs.intersection(TABS):
        raise ValueError(f"could not identify main tabs in {tree / 'public/index.html'}")
    return parser.tabs


def number(value):
    return type(value) in (int, float) and math.isfinite(value) and value >= 0


def parse_run(log, warmup, seconds, gc_every):
    entries = []
    for line in log.splitlines():
        tag, _, data = line.partition(" ")
        if tag in ("sample", "gc-sample"):
            entries.append((tag, json.loads(data)))
    pages = [json.loads(line[5:]) for line in log.splitlines() if line.startswith("page ")]
    if len(entries) != warmup + seconds + 1 or len(pages) != 1:
        raise ValueError("incomplete probe profile")
    # Start all footprint and CPU comparisons at the same post-warmup baseline.
    entries = entries[warmup:]
    samples = [s for _, s in entries]
    if not all(isinstance(s, list) and len(s) == 4 and all(map(number, s)) for s in samples):
        raise ValueError("invalid process counters")
    if any(b[0] <= a[0] or b[2] < a[2] or b[3] < a[3] for a, b in zip(samples, samples[1:])):
        raise ValueError("non-monotonic process counters")
    page = pages[0]
    if not isinstance(page, dict) or type(page.get("nodes")) != int or page["nodes"] < 1:
        raise ValueError("invalid DOM node count")
    for tick, (tag, _) in enumerate(entries):
        if (tag == "gc-sample") != (tick % gc_every == 0 or tick == seconds):
            raise ValueError("missing or unexpected post-GC sample")
    collected = [s for tag, s in entries if tag == "gc-sample"]
    first, last = collected[0], collected[-1]
    window = last[0] - first[0]
    if seconds >= MIN_SLOPE_SECONDS and window < MIN_SLOPE_SECONDS:
        raise ValueError("long profile has under ten measured minutes after GC")
    early = median(s[1] for s in collected if s[0] <= first[0] + window / 4)
    late = median(s[1] for s in collected if s[0] >= last[0] - window / 4)
    slope = growth_rate(collected, 1, 3600) if seconds >= MIN_SLOPE_SECONDS else None
    metrics = dict(start=first[1], end=last[1], peak=max(s[1] for s in samples),
                   growth=late - early, slope=slope, window=window, nodes=page["nodes"])
    rates = []
    for a, b in zip(samples, samples[1:]):
        scale = 100 / (b[0] - a[0])
        rates.append(((b[2] - a[2]) * scale, (b[3] - a[3]) * scale))
    scale = 100 / (last[0] - first[0])
    metrics.update(app_avg=(last[2] - first[2]) * scale, web_avg=(last[3] - first[3]) * scale,
                   app_peak=max(app for app, web in rates), web_peak=max(web for app, web in rates),
                   peak_cpu=max(app + web for app, web in rates))
    metrics["avg_cpu"] = metrics["app_avg"] + metrics["web_avg"]
    return metrics


def profile_source():
    """The page helpers and profiler, in load order. tests/view-lifecycle.test.js reads this too."""
    return (HERE / "tour.js").read_text() + (HERE / "profile.js").read_text()


def measure(build, probe, tabs, warmup, seconds):
    gc_every = 15 if seconds >= MIN_SLOPE_SECONDS else 2
    call = f"return await profile({json.dumps(tabs)}, {warmup}, {seconds}, {gc_every});"
    script = profile_source() + "\n" + call
    with demo_server(*build) as (stack, server, url, log):
        timeout = warmup + seconds + max(35, seconds // 5)
        child = start_probe(stack, probe, url, script,
                            ["--profile-pid", str(server.pid), "--seconds", str(timeout + 5)], log,
                            pre=f"localStorage.setItem('{app_name(build[1])}:tab', {json.dumps(tabs[0])});")
        wait_log(child, log, "^tour complete$", timeout, "scenario " + ", ".join(tabs))
        if server.poll() is not None:
            raise RuntimeError("demo server exited during profile")
        return parse_run(log.read_text(), warmup, seconds, gc_every)


def aggregate(runs):
    return {k: None if any(r[k] is None for r in runs) else median(r[k] for r in runs)
            for k in runs[0]}


def failures(base, head, limits):
    rate = "slope" if base["slope"] is not None and head["slope"] is not None else "growth"
    return [key for key in (rate, "peak", "avg_cpu") if head[key] - base[key] > limits[key]]


def cell(base, head, key):
    b, h = base[key], head[key]
    if key == "slope" and b is None and h is None:
        return "<10 min"
    digits = 0 if key == "nodes" and all(v is None or v == int(v) for v in (b, h)) else 1
    def fmt(v):
        return "n/a" if v is None else f"{v:.{digits}f}"
    delta = "n/a" if b is None or h is None else f"{h-b:+.{digits}f}"
    return f"{fmt(b)}/{fmt(h)} ({delta})"


def report(results, limits):
    print("\nBase/head (delta), medians across runs")
    for columns in (COLUMNS, {"app_avg": "App avg %", "app_peak": "App peak %",
                              "web_avg": "WebContent avg %", "web_peak": "WebContent peak %"}):
        rows = [["Scenario", *columns.values()]]
        for name, (base, head) in results.items():
            rows.append([name, *(cell(base, head, k) for k in columns)])
        widths = [max(map(len, column)) for column in zip(*rows)]
        for row in rows:
            print("  ".join(value.ljust(w) for value, w in zip(row, widths)).rstrip())
        print()
    short = all(b["slope"] is None for b, _ in results.values())
    memory_limit = (f"growth +{limits['growth']:g} MB" if short
                    else f"slope +{limits['slope']:g} MB/h (at least 10 measured minutes)")
    print(f"This run allows {memory_limit}, peak +{limits['peak']:g} MB "
          f"and average CPU +{limits['avg_cpu']:g} pp above base.")
    reasons = []
    for name, (b, h) in results.items():
        for key in failures(b, h, limits):
            unit = LIMITS[key][1]
            reasons.append(f"{name} {key} {h[key]-b[key]:+.3f} {unit} > {limits[key]:g} {unit}")
    print("FAIL " + "\nFAIL ".join(reasons) if reasons else "PASS all scenarios within thresholds")
    return int(bool(reasons))


def compare(a):
    runs, warmup, seconds = PRESETS[a.mode]
    runs = a.runs or runs
    with builds(a.base) as (sides, probe):
        tab_sets = {side: available(tree) for side, (_, tree) in sides.items()}
        common = []
        for tab in TABS:
            missing = [side for side, tabs in tab_sets.items() if tab not in tabs]
            if missing:
                print(f"Skipping {tab}: absent on {', '.join(missing)}")
            else:
                common.append(tab)
        if not common:
            raise ValueError("base and head have no comparable tabs")
        scenarios = {} if a.mode == "long" else {tab: [tab] for tab in common}
        scenarios["tab-cycle"] = common
        results = {name: {"base": [], "head": []} for name in scenarios}
        for side in ("base", "head"):
            print(f"Discarding first launch ({side}, {common[0]})", flush=True)
            measure(sides[side], probe, [common[0]], warmup, 4)
        for run in range(runs):
            for i, (name, tabs) in enumerate(scenarios.items()):
                order = ("base", "head") if (run + i) % 2 == 0 else ("head", "base")
                for side in order:
                    print(f"[{run+1}/{runs}] {name} {side}", flush=True)
                    result = measure(sides[side], probe, tabs, warmup, max(seconds, 8 * len(tabs)))
                    results[name][side].append(result)
        pairs = {name: (aggregate(pair["base"]), aggregate(pair["head"])) for name, pair in results.items()}
        return report(pairs, {k: getattr(a, k) for k in LIMITS})


def fixture_log(memory, warmup, gc_every, nodes=31, avg_cpu=5):
    """One-second monotonic counters. Memory includes discarded warm-up points."""
    lines = []
    for tick, mb in enumerate(memory):
        gc = (tick - warmup) % gc_every == 0 or tick == len(memory) - 1
        counters = [tick, mb, tick * avg_cpu / 200, tick * avg_cpu / 200]
        lines.append(("gc-sample " if gc else "sample ") + json.dumps(counters))
    return "\n".join([*lines, "page " + json.dumps({"nodes": nodes}), "tour complete"])


def test_quick_comparison(limits):
    from contextlib import nullcontext, redirect_stdout
    from io import StringIO
    from unittest.mock import patch

    # Published start/end/peak, average CPU and DOM from the identical-code log.
    # The log has no raw samples. Model a settled idle tab and a growing tab cycle
    # between its reported endpoints, with the cold Home readings during warm-up.
    rows = {
        "home": ((95.8, 61.9, 95.8, .4, 1962), (73.3, 52.0, 73.3, .3, 1327)),
        "coding": ((73.7, 52.4, 73.7, .4, 1370), (73.2, 51.9, 73.2, .3, 1370)),
        "machines": ((73.4, 52.1, 73.4, .4, 1330), (73.8, 52.5, 73.8, .4, 1330)),
        "sessions": ((73.9, 52.4, 73.9, .4, 1346), (73.6, 52.3, 73.6, .4, 1346)),
        "tab-cycle": ((78.1, 101.6, 101.6, 1.4, 2380), (77.7, 100.9, 102.0, 1.6, 2380)),
    }
    launches = {"base": 0, "head": 0}
    def replay(build, probe, tabs, warmup, seconds):
        side, _ = build
        launches[side] += 1
        name = "tab-cycle" if len(tabs) > 1 else tabs[0]
        start, end, peak, cpu, nodes = rows[name][int(side == "head")]
        memory = [start] * warmup + [end] * (seconds + 1)
        if name == "tab-cycle":
            memory[warmup:] = [start + (end - start) * t / seconds for t in range(seconds + 1)]
            memory[-2] = peak
        if launches[side] == 1 and side == "head":
            memory[-2] += 100  # Would fail the peak gate if the disposable launch leaked in.
        m = parse_run(fixture_log(memory, warmup, 2, nodes, cpu), warmup, seconds, 2)
        if name == "home" and launches[side] > 1:
            assert m["peak"] == m["start"] == end and m["growth"] == 0
        return m

    sides = {side: (side, None) for side in launches}
    args = argparse.Namespace(mode="quick", base=None, runs=None, **limits)
    output = StringIO()
    with (patch(__name__ + ".builds", return_value=nullcontext((sides, None))),
          patch(__name__ + ".available", return_value=set(rows) - {"tab-cycle"}),
          patch(__name__ + ".measure", side_effect=replay), redirect_stdout(output)):
        assert compare(args) == 0
    assert launches == {"base": 6, "head": 6}
    assert "PASS all scenarios" in output.getvalue() and "<10 min" in output.getvalue()


def test_long_comparison(limits):
    from contextlib import nullcontext, redirect_stdout
    from io import StringIO
    from unittest.mock import patch

    calls = []
    def replay(build, probe, tabs, warmup, seconds):
        side, _ = build
        calls.append((side, tuple(tabs), warmup, seconds))
        gc_every = 15 if seconds >= MIN_SLOPE_SECONDS else 2
        # Head retains 6 MB/h, just over the slope limit but below both MB limits.
        memory = [100 + t / 600 if side == "head" else 100 for t in range(warmup + seconds + 1)]
        return parse_run(fixture_log(memory, warmup, gc_every), warmup, seconds, gc_every)

    sides = {side: (side, None) for side in ("base", "head")}
    args = argparse.Namespace(mode="long", base=None, runs=None, **limits)
    output = StringIO()
    with (patch(__name__ + ".builds", return_value=nullcontext((sides, None))),
          patch(__name__ + ".available", return_value=set(TABS)),
          patch(__name__ + ".measure", side_effect=replay),
          redirect_stdout(output)):
        assert compare(args) == 1
    assert calls == [("base", TABS[:1], 32, 4), ("head", TABS[:1], 32, 4),
                     ("base", TABS, 32, 720), ("head", TABS, 32, 720)]
    assert sum(warmup + seconds for _, _, warmup, seconds in calls) == 26 * 60 + 16
    assert "FAIL tab-cycle slope +6.000 MB/h" in output.getvalue()


def test_release_settings():
    from unittest.mock import patch

    defaults = release_key(b"rustc", {})
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_PROFILE_RELEASE_LTO",
                "CARGO_BUILD_TARGET", "CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER"):
        assert defaults != release_key(b"rustc", {key: "value"})
    assert defaults != release_key(b"different rustc", {})

    with tempfile.TemporaryDirectory() as tmp:
        target = Path(tmp)
        binary = target / "triple/release/hunt"
        binary.parent.mkdir(parents=True)
        binary.touch(mode=0o755)
        artifact = dict(reason="compiler-artifact", executable=str(binary),
                        target={"name": "hunt", "kind": ["bin"]})
        messages = [dict(artifact, executable=str(target / "helper"),
                         target={"name": "build-script-build", "kind": ["custom-build"]}),
                    dict(artifact, executable=None), artifact, {"reason": "build-finished"}]
        with patch("subprocess.check_output", return_value="\n".join(map(json.dumps, messages))):
            assert release_binary(ROOT, target) == binary


def live_self_test(binary):
    probe = build_probe()
    present = available(ROOT)
    tabs = [tab for tab in TABS if tab in present]
    for scenario in [[tab] for tab in tabs] + [tabs]:
        name = scenario[0] if len(scenario) == 1 else "tab-cycle"
        metrics = measure((binary, ROOT), probe, scenario, 0, max(1, 2 * len(scenario) - 2))
        print(f"{name}: {metrics['nodes']} DOM nodes", flush=True)


def self_test():
    test_release_settings()
    subprocess.run(["node", "--test", "--test-name-pattern=perfcheck readiness",
                    ROOT / "tests/view-lifecycle.test.js"], check=True)
    limits = {k: default for k, (default, _) in LIMITS.items()}
    test_quick_comparison(limits)
    test_long_comparison(limits)

    # Quartile medians ignore endpoint outliers.
    raw = [200, 190] + [80, 100, 100, 100, 100, 100, 103, 999, 103, 103, 103, 103, 120]
    log = fixture_log(raw, 2, 1, avg_cpu=25)
    m = parse_run(log, 2, 12, 1)
    assert (m["start"], m["end"], m["growth"], m["peak"], m["slope"]) == (80, 120, 3, 999, None)
    assert m["nodes"] == 31 and m["peak_cpu"] == m["avg_cpu"] == 25
    assert m["app_peak"] == m["web_peak"] == 12.5
    assert aggregate([m, dict(m, peak=900), dict(m, peak=101)])["peak"] == 900
    for broken in (log.replace("gc-sample ", "", 1), log.replace("[3,", "[2,"),
                   log.replace("100,", "NaN,", 1), log.replace("gc-sample [2,", "sample [2,")):
        try:
            parse_run(broken, 2, 12, 1)
        except ValueError:
            continue
        raise AssertionError("invalid samples accepted")

    # Uncollected samples can set peak, but cannot move the growth gate.
    short = [80, 999, 100, 999, 102, 200, 103, 200, 103, 200, 103, 200, 103, 50, 105, 50, 120]
    retained = parse_run(fixture_log(short, 0, 2), 0, 16, 2)
    assert retained["growth"] == 5 and retained["peak"] == 999

    # A 10-minute GC series grows at 6 MB/h. Large uncollected spikes and
    # one post-GC outlier cannot determine its median pairwise slope.
    duration = MIN_SLOPE_SECONDS
    memory = [100 + t / 600 if t % 15 == 0 else 200 + t for t in range(duration + 1)]
    memory[-1] += 50
    long_log = fixture_log(memory, 0, 15)
    long = parse_run(long_log, 0, duration, 15)
    assert math.isclose(long["slope"], 6) and long["peak"] == 799
    try:
        parse_run(long_log.replace("[600,", "[599.9,"), 0, duration, 15)
    except ValueError:
        pass
    else:
        raise AssertionError("short GC window accepted for long slope")
    for metrics, gated in ((m, ("growth", "peak", "avg_cpu")), (long, ("slope", "peak", "avg_cpu"))):
        at_limit = dict(metrics)
        for key in gated:
            at_limit[key] += limits[key]
        assert not failures(metrics, at_limit, limits)
        for key in gated:
            assert failures(metrics, dict(at_limit, **{key: at_limit[key] + 0.01}), limits) == [key]
    print("Perfcheck self-test passed (five identical-code log cases, long plan and timing, warm-up, GC windows and thresholds)")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    modes = p.add_mutually_exclusive_group()
    for mode in ("quick", "long"):
        modes.add_argument("--" + mode, dest="mode", action="store_const", const=mode)
    p.set_defaults(mode="normal")
    p.add_argument("--base", metavar="REF", help="exact base ref (default: merge-base of HEAD and origin/main)")
    p.add_argument("--runs", type=int, help="paired repetitions per scenario")
    tests = p.add_mutually_exclusive_group()
    tests.add_argument("--self-test-live", type=Path, metavar="BINARY",
                       help="smoke-test each scenario with a local release and report live WKWebView DOM counts")
    tests.add_argument("--self-test", action="store_true")
    for k, (default, unit) in LIMITS.items():
        env = "PERFCHECK_" + k.upper()
        p.add_argument("--" + k.replace("_", "-"), dest=k, type=float, default=os.getenv(env, str(default)),
                       help=f"allowed head increase in {unit} (default {default}, env {env})")
    a = p.parse_args()
    if (a.runs is not None and a.runs < 1) or not all(number(getattr(a, k)) for k in LIMITS):
        p.error("runs must be positive and thresholds finite and nonnegative")
    if a.self_test:
        self_test()
        return 0
    if sys.platform != "darwin":
        p.error("live profiling requires macOS")
    if a.self_test_live:
        live_self_test(a.self_test_live)
        return 0
    return compare(a)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(2))
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        print("Perfcheck error:", exc, file=sys.stderr)
        sys.exit(2)

On macOS, prepare each checkout with `npm ci --ignore-scripts && npm run build:prep`, then run `cargo build --release` in each checkout’s `src-tauri` directory. Set `BASE` to the base checkout directory. From the head checkout, run

```sh
base_bin=$(cd "$BASE" && node -p "require('./package.json').name.replace(/-desktop$/, '')")
python3 -I scripts/memgate/memgate.py \
  --base-bin "$BASE/src-tauri/target/release/$base_bin" --base-res "$BASE" \
  --head-bin src-tauri/target/release/hunt --head-res .
```

The gate uses three runs per side and a 200 MB budget by default. Use `--runs` and `--budget` to override them. The harness compiles `scripts/memgate/probe.swift` into a temporary directory on each run; set `HUNT_PROBE` to a prebuilt probe to skip that, as CI does. The UI smoke uses the same probe: `python3 -E -s -B scripts/memgate/smoke.py --bin src-tauri/target/release/hunt --res .`

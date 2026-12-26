// Size, speed and memory of each allocator: node run.mjs [reps]
import { readFileSync, readdirSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { execFileSync } from "node:child_process";
const here = import.meta.dirname + "/out/";
const kinds = ["small", "mixed", "large", "app"];
if (process.argv[2] === "one") {
  const { instance } = await WebAssembly.instantiate(readFileSync(here + process.argv[3] + ".wasm"), {});
  const e = instance.exports, k = +process.argv[4], t = process.cpuUsage();
  const r = e.work(k), u = process.cpuUsage(t);
  console.log(JSON.stringify([u.user / 1000 + u.system / 1000, e.memory.buffer.byteLength, e.peak(), r]));
} else {
  const reps = +(process.argv[2] ?? 5);
  const names = readdirSync(here).filter(f => f.endsWith(".size.wasm")).map(f => f.slice(0, -10));
  const size = n => { const b = readFileSync(here + n + ".size.wasm"); return [b.length, gzipSync(b, { level: 9 }).length]; };
  const base = size("bump");
  const rows = names.map(n => {
    const [raw, gz] = size(n);
    const row = { name: n, bytes: raw - base[0], gz: gz - base[1] };
    kinds.forEach((w, k) => {
      if (n === "bump") return;
      let best = Infinity, mem = 0;
      for (let i = 0; i < reps; i++) {
        try {
          const [ms, m] = JSON.parse(execFileSync(process.execPath, [import.meta.filename, "one", n, k], { stdio: ["ignore", "pipe", "ignore"], timeout: 120000 }));
          best = Math.min(best, ms); mem = m;
        } catch { best = NaN; break; }
      }
      row[w + " ms"] = Math.round(best); row[w + " MiB"] = +(mem / 2 ** 20).toFixed(1);
    });
    return row;
  });
  console.table(rows.sort((a, b) => a.bytes - b.bytes));
}

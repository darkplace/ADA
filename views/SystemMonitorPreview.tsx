// Deterministic visual entry point; it connects no probes and does not modify the app.
import { mount, View } from "nsh";
import { lang } from "./store";
import { System } from "./screens/panels/System";
import { recordSystem, type SystemProcess } from "./system-probes";

const processes: SystemProcess[] = [
  { pid: 1, kind: "app", origin: "app", command: "ada", name: "ADA", cpu: 2.5, memoryMb: 210 },
  { pid: 2, kind: "other", origin: "service", name: "builder", cpu: 4.2, memoryMb: 128 },
  { pid: 3, kind: "llama", origin: "service", command: "llama-server --port 8080", name: "llama-server", cpu: 18.4, memoryMb: 2048 },
  { pid: 4, kind: "shell", origin: "app", name: "nsh", cpu: 0.3, memoryMb: 32 },
  { pid: 5, kind: "comfy", origin: "service", name: "ComfyUI", cpu: 1.2, memoryMb: 512 },
  { pid: 6, kind: "other", origin: "app", name: "worker", cpu: 0.1, memoryMb: 24 },
];
for (let i = 0; i < 30; i++) recordSystem({
  at: i * 2000,
  hostname: "ada-host",
  cpu: { usage: (25 + Math.sin(i * .6) * 15) / 100, cores: 24, load: [3.12, 2.98, 2.87] },
  memory: { used: (8 + i / 30) * 1073741824, total: 32 * 1073741824, free: (24 - i / 30) * 1073741824 },
  self: { cpu: 2.5, memoryMb: 210, count: 3 },
  gpus: [{ name: "GPU", utilization: 40 + Math.sin(i * .3) * 24, memoryUsed: 4 * 1073741824, memoryTotal: 16 * 1073741824, temperature: 54 }],
  processes,
});

mount(() => <View class="h-full w-full bg-background" style={{ direction: lang() === "ar" ? "rtl" : "ltr" }}><System /></View>);

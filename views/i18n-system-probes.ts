import type { Lang } from "./types";

const rows: [string, string, string, string][] = [
  ["probeWaiting", "Waiting for a sample", "Esperando una muestra", "بانتظار عينة"],
  ["probeBalance", "Provider balance (USD)", "Saldo del proveedor (USD)", "رصيد المزوّد (USD)"],
  ["probeTotal", "Total", "Total", "الإجمالي"],
  ["probeUsed", "Used", "Usado", "المستخدم"],
  ["probeRemaining", "Remaining", "Disponible", "المتبقي"],
  ["resource.hint","Live CPU, memory, GPU and storage, the processes ADA owns, and the plugins and services it started.","CPU, memoria, GPU y almacenamiento en vivo, los procesos de ADA y los plugins y servicios que ha iniciado.","CPU والذاكرة وGPU والتخزين مباشرة، وعمليات ADA، والإضافات والخدمات التي شغّلها."],
  ["resource.plugins","Plugins","Plugins","الإضافات"],
  ["resource.pluginsHint","Enabled plugins and the programs or containers they declared under services. Only their own process tree is counted.","Plugins activos y los programas o contenedores que declaran en services. Solo se cuenta su propio árbol de procesos.","الإضافات المفعّلة والبرامج أو الحاويات التي تعلنها في services. تُحتسب شجرة عمليات كل إضافة فقط."],
  ["resource.noPlugins","No enabled plugin reports resources.","Ningún plugin activo declara recursos.","لا توجد إضافة مفعّلة تعلن موارد."],
  ["resource.title","Resource monitor","Monitor de recursos","مراقب الموارد"],
  ["resource.live","Live","En vivo","مباشر"],
  ["resource.paused","Paused","En pausa","متوقف مؤقتًا"],
  ["resource.cpu","CPU","CPU","CPU"],
  ["resource.memory","Memory","Memoria","الذاكرة"],
  ["resource.gpu","GPU","GPU","GPU"],
  ["resource.app","ADA","ADA","ADA"],
  ["resource.processes","Processes","Procesos","العمليات"],
  ["resource.containers","Containers","Contenedores","الحاويات"],
  ["resource.noGpu","No GPU detected.","No se detecta ninguna GPU.","لم يُكتشف أي GPU."],
  ["resource.unified","Unified","Unificada","موحّدة"],
  ["resource.peak","peak {n}%","pico {n}%","الذروة {n}%"],
  ["resource.max","max","máx","الأقصى"],
  ["resource.mean","mean","media","المتوسط"],
  ["resource.peakLabel","peak","pico","الذروة"],
  ["resource.warn","warn","aviso","تحذير"],
  ["resource.error","error","error","خطأ"],
  ["resource.warnAria","Warn at {label}","Aviso de {label}","تحذير عند {label}"],
  ["resource.errorAria","Error at {label}","Error de {label}","خطأ عند {label}"],
  ["resource.resume","Resume","Reanudar","استئناف"],
  ["resource.pause","Pause","Pausar","إيقاف مؤقت"],
  ["resource.refreshNow","Refresh now","Actualizar ahora","تحديث الآن"],
  ["resource.load","Load {load}","Carga {load}","الحمل {load}"],
  ["resource.memorySub","{used} of {total} · {free} free","{used} de {total} · {free} libres","{used} من {total} · {free} متاح"],
  ["resource.memoryApps","Apps","Apps","التطبيقات"],
  ["resource.memorySystem","System","Sistema","النظام"],
  ["resource.memoryCompressed","Compressed","Comprimida","المضغوطة"],
  ["resource.memoryFree","Free","Libre","المتاح"],
  ["resource.appProcesses","The app and everything it started, {n} processes","La app y todo lo que inició, {n} procesos","التطبيق وكل ما شغّله، {n} من العمليات"],
  ["resource.process","Process","Proceso","العملية"],
  ["resource.memoryHeader","Memory","Memoria","الذاكرة"],
  ["resource.noProcess","No process reported yet.","Aún no se ha reportado ningún proceso.","لم تُبلّغ أي عملية بعد."],
  ["resource.reading","Reading the machine…","Leyendo la máquina…","جارٍ قراءة الجهاز…"],
  ["resource.util","{n}% util","{n}% de uso","{n}% استخدام"],
  ["resource.dockerUnavailable", "Docker is not read by this shell.", "Este shell no lee Docker.", "لا تقرأ هذه الواجهة Docker."],
];

export const SYSTEM_PROBE_STRINGS: Partial<Record<Lang, Record<string, string>>> & Record<"en" | "es" | "ar", Record<string, string>> = { en: {}, es: {}, ar: {} };
for (const [key, en, es, ar] of rows) {
  SYSTEM_PROBE_STRINGS.en[key] = en;
  SYSTEM_PROBE_STRINGS.es[key] = es;
  SYSTEM_PROBE_STRINGS.ar[key] = ar;
}

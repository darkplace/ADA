const DEFAULT_ASSET_STYLE = "clean shapes, clear silhouette, limited palette, soft even light, no text"

/*
  The prompt compiler: one typed contract per asset family, a deterministic renderer for every local
  model, and a critic that catches the mistakes the models punish (text in UI assets, a sprite off its
  baseline, a video that is not a loop). The optional local LLM only fills the fields; it never rewrites
  the contract.
*/

export const PROMPT_FAMILIES = [
  "free",
  "ui",
  "button",
  "icon",
  "logo",
  "sprite",
  "prop",
  "tile",
  "illustration",
  "background",
  "mockup",
  "vfx",
  "concept",
  "mesh",
  "video",
  "world",
  "edit",
  "gameui",
  "print",
  "packaging",
  "social",
  "texture",
  "dataviz",
] as const
export type PromptFamily = (typeof PROMPT_FAMILIES)[number]

export type PromptVariantLabel = "safe" | "bold" | "experimental"

export interface PromptSpec {
  subject: string
  action: string
  setting: string
  composition: string
  style: string
  palette: string
  lighting: string
  camera: string
  constraints: string[]
  negative: string[]
}

export interface PromptStudioRequest {
  brief: string
  presetId?: string
  workflow?: string
  style?: string
  family?: PromptFamily
}

/** One agentic turn: keep the brief and the current spec, change only what the instruction asks. */
export interface PromptRefineRequest extends PromptStudioRequest {
  spec: PromptSpec
  instruction: string
}

export interface PromptVariant {
  label: PromptVariantLabel
  spec: PromptSpec
  why: string
}

export interface PromptProposal {
  id: string
  label: PromptVariantLabel
  prompt: string
  spec: PromptSpec
  why: string
  notes: string[]
  source: "llm" | "rules"
}

export interface PromptStudioResult {
  engine: "llm" | "rules"
  proposals: PromptProposal[]
  note?: string
}

const FAMILY_BY_PRESET: Record<string, PromptFamily> = {
  "ui-frame": "ui",
  "ui-button": "button",
  "app-icon": "icon",
  "app-icon-redmond": "icon",
  icon: "icon",
  logo: "logo",
  "character-sprite": "sprite",
  "character-sprite-hd": "sprite",
  "character-turnaround": "sprite",
  "character-walk": "sprite",
  "prop-sprite": "prop",
  "object-sheet": "prop",
  tile: "tile",
  "ui-illustration": "illustration",
  "ui-background": "background",
  "ui-mockup": "mockup",
  "vfx-sheet": "vfx",
  concept: "concept",
  edit: "edit",
  variant: "edit",
  animate: "video",
  "scene-video": "video",
  "mesh-3d": "mesh",
}

const CONTRACTS: Record<PromptFamily, string> = {
  free: "follow the brief, coherent composition",
  ui: "one rectangular UI panel filling the entire square edge to edge, flat front view, crisp edges, empty center, 9-slice-safe uniform border, no text, no icons",
  button: "one wide rectangular app button, 4:1 landscape, flat front view, empty center, crisp edges, no text, no icons",
  icon: "one app icon, bold simple silhouette filling most of the square, flat vector, centered, transparent background, no text",
  logo: "one minimal logo mark, flat vector, bold simple silhouette, centered, transparent background, no text",
  sprite:
    "32 px pixel art, full-body character sprite, side view, centered, feet on the same baseline, limited palette, 1 px dark outline, flat background, no text",
  prop: "32 px pixel art, game prop, three-quarter view, centered, limited palette, 1 px dark outline, flat background, no text",
  tile: "seamless 32 px pixel-art tile, top-down, edge to edge, limited palette, no text, no border",
  illustration: "one app illustration for an empty state, soft shapes, limited palette, flat background, no text",
  background: "one seamless app background texture, subtle contrast, flat view, no text",
  mockup: "a whole app screen mockup, visible layout blocks, flat front view, coherent spacing, no readable text",
  vfx: "a 4 by 4 VFX sprite sheet, frames in reading order, seamless loop, flat background, no text",
  concept: "game asset concept art, centered, neutral background, clear silhouette, no text",
  mesh: "Single isolated object, full object visible, centered, neutral background, even light, no text",
  video: "Two second seamless loop, one clear action, camera locked, no cuts, no text",
  world: "360 degree equirectangular panorama, seamless left and right edges, level horizon, no text, no people",
  edit: "edit the source image only as instructed; keep pose, silhouette, palette and style",
  gameui: "a game UI screen or HUD element, consistent spacing, readable layout blocks, no readable text",
  print: "a print layout with clear hierarchy and safe margins, flat front view, no readable text",
  packaging: "a product packaging mockup, front view, studio light, clear label area, no readable text",
  social: "a social media layout with a bold focal area and safe margins, no readable text",
  texture: "a seamless texture, top-down, even light, no text",
  dataviz: "a data visualization with clean geometry, limited palette, no readable text",
}

const COMPOSITIONS: Record<PromptFamily, string> = {
  free: "clear focal point, balanced composition",
  ui: "centered, symmetrical, generous empty middle",
  button: "centered, horizontal, even border on all four sides",
  icon: "centered, one subject, generous negative space",
  logo: "centered, one mark, balanced negative space",
  sprite: "centered, full body, feet on one baseline",
  prop: "centered, three-quarter view, readable at small size",
  tile: "flat top-down view, uniform pattern, edges meet",
  illustration: "centered scene with one clear focal point",
  background: "flat, even texture, no focal point",
  mockup: "straight-on screen view, clear grid, realistic spacing",
  vfx: "four by four grid, identical framing, reading order",
  concept: "three-quarter view, centered, clear silhouette",
  mesh: "centered, full object in frame, orthographic feel",
  video: "one locked shot, subject centered, room for motion",
  world: "eye-level horizon, wide establishing view, seam at the back",
  edit: "same framing and crop as the source",
  gameui: "centered screen layout, clear panels and spacing",
  print: "flat front view, balanced margins, clear hierarchy",
  packaging: "centered product, front label area, studio background",
  social: "centered focal area, safe margins, bold composition",
  texture: "flat top-down view, uniform pattern, edges meet",
  dataviz: "centered chart, clean labels absent, balanced spacing",
}

const DEFAULT_STYLES: Record<PromptFamily, string> = {
  free: "coherent style, clear shapes",
  ui: "flat vector, crisp edges, subtle depth",
  button: "flat vector, crisp edges, tactile highlight",
  icon: "flat vector, bold silhouette, two-tone",
  logo: "minimal vector, geometric, two colors",
  sprite: "pixel art, limited palette, crisp pixels",
  prop: "pixel art, limited palette, crisp pixels",
  tile: "pixel art, seamless, limited palette",
  illustration: "soft vector shapes, limited palette",
  background: "subtle texture, low contrast",
  mockup: "clean product UI, coherent spacing",
  vfx: "pixel art, high contrast, crisp pixels",
  concept: "painterly concept art, clear shapes",
  mesh: "clean surface, even light, neutral background",
  video: "cinematic, natural motion, soft light",
  world: "coherent 360 scene, natural light, seamless edges",
  edit: "preserve the source style",
  gameui: "dark game interface, crisp panels, high contrast",
  print: "editorial layout, crisp typography blocks absent, strong composition",
  packaging: "premium packaging, studio product photography",
  social: "bold graphic layout, scroll-stopping composition",
  texture: "photoreal PBR texture, tileable, even light",
  dataviz: "minimal data visualization, clean lines, limited palette",
}

const DEFAULT_PALETTES: Partial<Record<PromptFamily, string>> = {
  ui: "one accent color, dark neutral interior",
  button: "one saturated surface, darker edge",
  icon: "two tones plus one accent",
  logo: "two brand colors",
  sprite: "eight colors or fewer",
  prop: "eight colors or fewer",
  tile: "six colors or fewer",
  illustration: "four muted colors plus one accent",
  mockup: "one accent, neutral surfaces",
  concept: "limited palette, one accent",
  video: "natural palette, one accent",
  world: "natural palette, one accent",
  gameui: "two neutrals, one accent, one rarity color",
  print: "two inks plus paper white",
  packaging: "brand color, neutral ground, one accent",
  social: "bold brand palette, one accent",
  texture: "natural material colors, low contrast",
  dataviz: "one accent plus neutral series",
}

const DEFAULT_LIGHTING: Partial<Record<PromptFamily, string>> = {
  ui: "soft even light, no harsh shadow",
  button: "soft top light, subtle inner highlight",
  icon: "flat even light, no shadow",
  logo: "flat even light, no shadow",
  sprite: "flat even light, no shadow",
  prop: "flat even light, no shadow",
  tile: "flat even light, no shadow",
  illustration: "soft directional light, gentle shadows",
  mockup: "soft ambient light, no glare",
  concept: "dramatic three-point light, clear rim",
  mesh: "even studio light, no hard shadow",
  video: "soft cinematic light, gentle falloff",
  world: "natural daylight, level exposure",
  edit: "match the source light",
  gameui: "soft interface light, no glare",
  print: "flat studio light, no glare",
  packaging: "soft studio light, gentle shadow",
  social: "bright even light, strong focal contrast",
  texture: "flat even light, no shadow",
  dataviz: "flat even light, no glare",
}

const FIXED_COMPOSITION = new Set<PromptFamily>([
  "ui",
  "button",
  "icon",
  "logo",
  "sprite",
  "prop",
  "tile",
  "mesh",
  "gameui",
  "print",
  "packaging",
  "social",
  "texture",
  "dataviz",
])

const DEFAULT_CAMERA: Partial<Record<PromptFamily, string>> = {
  ui: "straight-on front view",
  button: "straight-on front view",
  icon: "straight-on front view",
  logo: "straight-on front view",
  sprite: "side view, eye level",
  prop: "three-quarter view, eye level",
  tile: "top-down view",
  illustration: "eye level, medium wide",
  mockup: "straight-on screen view",
  concept: "three-quarter view, medium lens",
  mesh: "three-quarter view, long lens",
  video: "locked camera, medium shot",
  world: "eye level, 360 panorama",
  gameui: "straight-on screen view",
  print: "straight-on front view",
  packaging: "straight-on product view",
  social: "straight-on layout view",
  texture: "top-down view",
  dataviz: "straight-on chart view",
}

export function familyContract(family: PromptFamily): string {
  return CONTRACTS[family]
}

export function familyForPreset(presetId?: string): PromptFamily {
  return (presetId && FAMILY_BY_PRESET[presetId]) || "concept"
}

function clean(value: unknown, limit: number): string {
  return typeof value === "string" ? value.replace(/\s+/g, " ").trim().slice(0, limit) : ""
}

function unique(values: string[]): string[] {
  const seen = new Set<string>()
  const out: string[] = []
  for (const value of values) {
    const key = value.toLowerCase()
    if (!value || seen.has(key)) continue
    seen.add(key)
    out.push(value)
  }
  return out
}

/** The contract is fixed per family; the LLM can only fill the descriptive fields. */
export function normalizeSpec(raw: Partial<PromptSpec>, family: PromptFamily, style?: string): PromptSpec {
  let subject = clean(raw.subject, 600) || "a simple abstract shape"
  if (family === "ui" || family === "button" || family === "icon" || family === "logo") {
    subject = subject
      .replace(/,?\s*(?:centered and )?isolated on [^,]+/gi, "")
      .replace(/,?\s*(?:on|against) (?:a |an )?[^,]*background/gi, "")
      .replace(/\s{2,}/g, " ")
      .trim()
  }
  return {
    subject,
    action: clean(raw.action, 300),
    setting: clean(raw.setting, 300),
    composition: FIXED_COMPOSITION.has(family) ? COMPOSITIONS[family] : clean(raw.composition, 300) || COMPOSITIONS[family],
    style: clean(raw.style, 300) || clean(style, 300) || DEFAULT_STYLES[family],
    palette: clean(raw.palette, 200) || DEFAULT_PALETTES[family] || "",
    lighting: clean(raw.lighting, 200) || DEFAULT_LIGHTING[family] || "",
    camera: clean(raw.camera, 200) || DEFAULT_CAMERA[family] || "",
    constraints: unique([...(Array.isArray(raw.constraints) ? raw.constraints.map((entry) => clean(entry, 220)).filter(Boolean) : []), CONTRACTS[family]]),
    negative: unique(Array.isArray(raw.negative) ? raw.negative.map((entry) => clean(entry, 220)).filter(Boolean) : []),
  }
}

export function compilePrompt(spec: PromptSpec, family: PromptFamily): string {
  const clauses =
    family === "video"
      ? [spec.subject, spec.action, spec.setting, spec.camera, spec.lighting, spec.composition, spec.style, spec.palette, ...spec.constraints]
      : family === "ui" || family === "button"
        ? [spec.subject, ...spec.constraints, spec.composition, spec.style, spec.palette, spec.lighting, spec.camera]
        : [spec.subject, spec.action, spec.setting, spec.composition, spec.style, spec.palette, spec.lighting, spec.camera, ...spec.constraints]

  const body = unique(clauses.filter(Boolean)).join(", ").replace(/\s+/g, " ").trim()
  let prompt = body.endsWith(".") ? body : `${body}.`

  if (family === "edit" && !/^edit the source image/i.test(prompt)) {
    prompt = `Edit the source image: ${prompt} Keep the pose, silhouette, palette and style; change only what the instruction asks.`
  }
  if (family === "mesh" && !/single isolated object/i.test(prompt)) {
    prompt = `${prompt} Single isolated object, full object visible, centered, neutral background, even light, no text.`
  }
  if (family === "video" && !/two second seamless loop/i.test(prompt)) {
    prompt = `${prompt} Two second seamless loop, one clear action, camera locked, no cuts, no text.`
  }

  return prompt.replace(/\s+/g, " ").slice(0, 1400)
}

const CONTRADICTIONS: [RegExp, RegExp][] = [
  [/\bminimal\b/i, /\b(ornate|baroque|highly detailed)\b/i],
  [/\bphotorealistic\b/i, /\b(pixel art|flat vector|cartoon)\b/i],
  [/\btransparent background\b/i, /\b(solid background|full background|scene background)\b/i],
  [/\bno text\b/i, /\b(with text|readable text|typography|lettering)\b/i],
]

/** Diagnostics are shown beside a proposal; they never rewrite the prompt silently. */
export function critiquePrompt(prompt: string, spec: PromptSpec, family: PromptFamily): string[] {
  const notes: string[] = []
  if (!spec.subject.trim()) notes.push("The subject is empty.")
  if (prompt.length > 1200) notes.push("The prompt is long; the model may drop the last clauses.")
  if ((family === "ui" || family === "button") && !/empty center/i.test(prompt)) notes.push("UI assets need an empty center.")
  if ((family === "ui" || family === "button") && !/no text/i.test(prompt)) notes.push("UI assets need an explicit no-text clause.")
  if (family === "sprite" && !/baseline/i.test(prompt)) notes.push("Sprites need a shared baseline.")
  if (family === "sprite" && !/palette/i.test(prompt)) notes.push("Sprites need a limited palette.")
  if (family === "video" && !/loop/i.test(prompt)) notes.push("Video needs a loop clause.")
  if (family === "video" && !/no cuts/i.test(prompt)) notes.push("Video needs a no-cuts clause.")
  if (family === "world" && !/equirect/i.test(prompt)) notes.push("World panoramas need an equirectangular clause.")
  if (family === "world" && !/seamless/i.test(prompt)) notes.push("World panoramas need seamless edges.")
  for (const [left, right] of CONTRADICTIONS) {
    if (left.test(prompt) && right.test(prompt)) notes.push(`Possible contradiction: ${left.source} and ${right.source}.`)
  }
  return notes
}

function proposal(
  label: PromptVariantLabel,
  spec: PromptSpec,
  family: PromptFamily,
  why: string,
  source: PromptProposal["source"],
): PromptProposal {
  const prompt = compilePrompt(spec, family)
  return { id: label, label, prompt, spec, why, notes: critiquePrompt(prompt, spec, family), source }
}

export function ruleProposals(request: PromptStudioRequest): PromptProposal[] {
  const family = request.family ?? familyForPreset(request.presetId)
  const base = normalizeSpec({ subject: request.brief, style: request.style }, family, request.style)
  const safe = proposal("safe", base, family, "Keeps the family contract and a familiar composition.", "rules")
  const bold = proposal(
    "bold",
    {
      ...base,
      style: `${base.style}, bold graphic shapes, high contrast, strong silhouette`,
      palette: base.palette ? `${base.palette}, one vivid accent` : "one vivid accent",
      lighting: base.lighting ? `${base.lighting}, stronger rim light` : "strong rim light",
    },
    family,
    "More contrast and a stronger silhouette without breaking the contract.",
    "rules",
  )
  const experimental = proposal(
    "experimental",
    {
      ...base,
      style: `${base.style}, unexpected material, art-directed, coherent but surprising`,
      camera: base.camera ? `${base.camera}, slightly unusual angle` : "slightly unusual angle",
    },
    family,
    "A less obvious material or angle; still the same asset type.",
    "rules",
  )
  return [safe, bold, experimental]
}

export function ruleResult(request: PromptStudioRequest, note?: string): PromptStudioResult {
  return { engine: "rules", proposals: ruleProposals(request), ...(note ? { note } : {}) }
}

/** The director returns one object; accept both a single spec and a variants array. */
function jsonObjects(raw: string): string[] {
  const objects: string[] = []
  let start = -1
  let depth = 0
  let inString = false
  let escaped = false
  for (let index = 0; index < raw.length; index++) {
    const char = raw[index]
    if (inString) {
      if (escaped) escaped = false
      else if (char === "\\") escaped = true
      else if (char === '"') inString = false
      continue
    }
    if (char === '"') inString = true
    else if (char === "{") {
      if (depth === 0) start = index
      depth += 1
    } else if (char === "}") {
      depth -= 1
      if (depth === 0 && start >= 0) {
        objects.push(raw.slice(start, index + 1))
        start = -1
      }
    }
  }
  return objects
}

function objectAt(raw: string, start: number): string | null {
  let depth = 0
  let inString = false
  let escaped = false
  for (let index = start; index < raw.length; index++) {
    const char = raw[index]
    if (inString) {
      if (escaped) escaped = false
      else if (char === "\\") escaped = true
      else if (char === '"') inString = false
      continue
    }
    if (char === '"') inString = true
    else if (char === "{") depth += 1
    else if (char === "}") {
      depth -= 1
      if (depth === 0) return raw.slice(start, index + 1)
    }
  }
  return null
}

export function parseDirectorJson(raw: string, family: PromptFamily = "concept"): PromptVariant[] {
  let parsed: Record<string, unknown> | null = null
  const candidates: string[] = []
  const answerStart = raw.lastIndexOf('{"variants"')
  if (answerStart >= 0) {
    const answer = objectAt(raw, answerStart)
    if (answer) candidates.push(answer)
  }
  candidates.push(...jsonObjects(raw).reverse())
  for (const candidate of candidates) {
    try {
      const value = JSON.parse(candidate) as Record<string, unknown>
      if (value && typeof value === "object" && (value.variants || typeof value.subject === "string")) {
        parsed = value
        break
      }
    } catch {
      // The prompt echo can contain braces; the answer is the last parseable object.
    }
  }
  if (!parsed) throw new Error("The director did not return usable JSON.")
  const rawVariants = Array.isArray(parsed.variants) ? parsed.variants : [parsed]
  const labels: PromptVariantLabel[] = ["safe", "bold", "experimental"]
  const variants: PromptVariant[] = []
  const used = new Set<PromptVariantLabel>()
  rawVariants.slice(0, 3).forEach((entry, index) => {
    if (!entry || typeof entry !== "object") return
    const record = entry as Record<string, unknown>
    const specRecord = (record.spec && typeof record.spec === "object" ? record.spec : record) as Record<string, unknown>
    const labelRaw = typeof record.label === "string" ? record.label.toLowerCase() : ""
    const wanted = labels.includes(labelRaw as PromptVariantLabel) ? (labelRaw as PromptVariantLabel) : labels[index]
    const label = used.has(wanted) ? (labels.find((candidate) => !used.has(candidate)) ?? wanted) : wanted
    used.add(label)
    const spec: Partial<PromptSpec> = {
      subject: clean(specRecord.subject, 600),
      action: clean(specRecord.action, 300),
      setting: clean(specRecord.setting, 300),
      composition: clean(specRecord.composition, 300),
      style: clean(specRecord.style, 300),
      palette: clean(specRecord.palette, 200),
      lighting: clean(specRecord.lighting, 200),
      camera: clean(specRecord.camera, 200),
      constraints: Array.isArray(specRecord.constraints) ? specRecord.constraints.map((item) => clean(item, 220)).filter(Boolean) : [],
      negative: Array.isArray(specRecord.negative) ? specRecord.negative.map((item) => clean(item, 220)).filter(Boolean) : [],
    }
    if (!spec.subject) return
    variants.push({ label, spec: normalizeSpec(spec, family), why: clean(record.why, 300) })
  })
  if (!variants.length) throw new Error("The director returned no usable variants.")
  return variants
}

function specFromRecord(record: Record<string, unknown>): Partial<PromptSpec> {
  return {
    subject: clean(record.subject, 600),
    action: clean(record.action, 300),
    setting: clean(record.setting, 300),
    composition: clean(record.composition, 300),
    style: clean(record.style, 300),
    palette: clean(record.palette, 200),
    lighting: clean(record.lighting, 200),
    camera: clean(record.camera, 200),
    constraints: Array.isArray(record.constraints) ? record.constraints.map((item) => clean(item, 220)).filter(Boolean) : [],
    negative: Array.isArray(record.negative) ? record.negative.map((item) => clean(item, 220)).filter(Boolean) : [],
  }
}

/** One object per call: the director is more reliable with a flat spec than with an array of variants. */
export function parseDirectorSpec(raw: string): Partial<PromptSpec> | null {
  const candidates: string[] = []
  const start = raw.lastIndexOf('{"subject"')
  if (start >= 0) {
    const answer = objectAt(raw, start)
    if (answer) candidates.push(answer)
  }
  candidates.push(...jsonObjects(raw).reverse())
  for (const candidate of candidates) {
    try {
      const value = JSON.parse(candidate) as Record<string, unknown>
      if (value && typeof value.subject === "string" && value.subject.trim()) return specFromRecord(value)
    } catch {
      // Try the next candidate.
    }
  }
  return null
}

export function directorProposal(raw: string, request: PromptStudioRequest, label: PromptVariantLabel): PromptProposal {
  const family = request.family ?? familyForPreset(request.presetId)
  const spec = parseDirectorSpec(raw)
  if (!spec) throw new Error("The director returned no usable spec.")
  return proposal(label, normalizeSpec(spec, family, request.style), family, DIRECTOR_WHY[label], "llm")
}

export const DIRECTOR_WHY: Record<PromptVariantLabel, string> = {
  safe: "Grounded and production-ready; keeps a familiar composition.",
  bold: "Stronger contrast and silhouette without breaking the contract.",
  experimental: "An unusual material or angle that still reads as the same asset.",
}

export function directorVariants(raw: string, request: PromptStudioRequest): PromptProposal[] {
  const family = request.family ?? familyForPreset(request.presetId)
  return parseDirectorJson(raw, family).map((variant) =>
    proposal(
      variant.label,
      normalizeSpec(variant.spec, family, request.style),
      family,
      variant.why || "A director variant that keeps the family contract.",
      "llm",
    ),
  )
}

/** A stable key for the cache and for in-flight de-duplication. */
export function promptRequestKey(request: PromptStudioRequest): string {
  return JSON.stringify({
    brief: clean(request.brief, 1200),
    presetId: request.presetId ?? "",
    workflow: request.workflow ?? "",
    style: clean(request.style, 600),
    family: request.family ?? "",
  })
}

export const DEFAULT_PROMPT_STYLE = DEFAULT_ASSET_STYLE

/** The director fills descriptive fields; compilation always reapplies the family contract. */
export function directorRequest(request: PromptStudioRequest) {
  const family = request.family ?? familyForPreset(request.presetId)
  const system = 'You are a local art director. Return only one JSON object with subject, action, setting, composition, style, palette, lighting, camera (strings), constraints and negative (arrays of strings). Write descriptive fields in English. Follow the brief and the fixed asset contract. No markdown, explanations or variants array.'
  const prompts = ruleProposals(request).map(entry => ({
    label: entry.label,
    prompt: `Create the ${entry.label} variant. Brief: ${request.brief.slice(0, 1200)}\nStyle: ${(request.style ?? "").slice(0, 600)}\nFixed family contract: ${familyContract(family)}\nDirection: ${entry.why}\nStarting spec: ${JSON.stringify(entry.spec)}\nCompiled reference: ${entry.prompt}\nReturn the single JSON spec.`,
  }))
  return { system, prompts }
}

/** Deterministic fallback when refining one proposal card without an LLM response. */
export function refineRuleProposal(
  request: PromptStudioRequest,
  entry: PromptProposal,
  instruction: string,
): PromptProposal {
  const family = request.family ?? familyForPreset(request.presetId)
  const extra = clean(instruction, 300)
  const nextSpec = normalizeSpec(
    {
      ...entry.spec,
      style: extra ? (entry.spec.style ? `${entry.spec.style}, ${extra}` : extra) : entry.spec.style,
    },
    family,
    request.style,
  )
  return proposal(entry.label, nextSpec, family, entry.why, "rules")
}

/** Single-card iterative refinement request for `ada.prompt.refine`. */
export function directorRefineRequest(
  request: PromptStudioRequest,
  spec: PromptSpec,
  instruction: string,
  label: PromptVariantLabel,
) {
  const family = request.family ?? familyForPreset(request.presetId)
  const system = 'You are a local art director. Return only one JSON object with subject, action, setting, composition, style, palette, lighting, camera (strings), constraints and negative (arrays of strings). Write descriptive fields in English. Apply the refinement instruction to the current spec while preserving the fixed family contract. No markdown or explanations.'
  return {
    system,
    prompts: [
      {
        label,
        prompt: `Refine this ${label} variant. Brief: ${request.brief.slice(0, 1200)}\nStyle: ${(request.style ?? "").slice(0, 600)}\nFixed family contract: ${familyContract(family)}\nCurrent spec: ${JSON.stringify(spec)}\nRefinement instruction: ${clean(instruction, 500)}\nReturn the updated single JSON spec.`,
      },
    ],
  }
}

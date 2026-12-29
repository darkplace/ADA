// The recipe of a generated asset and its reviewed 9-slice insets, as the viewer shows them.
//
//   views → app   assets.recipe    { projectId, assetId }
//                 assets.slice.set { projectId, assetId, slice: { left, top, right, bottom } }
//   app → views   assets.recipe    { projectId, assetId, recipe } | { …, reason }
//                 assets.slice     { projectId, assetId, recipe } | { …, error }
//
// One flight at a time: a read is never posted while another is in the air; the latest selection
// is what the next read asks for. A slice write is disabled while it waits, and its answer only
// lands on the box that asked for it. The shell keeps the recipe in
// `<project>/.ada/media/<assetId>.json`; nothing here writes a file.
import { host, signal } from "nsh";
import { t } from "./store";
import type { AssetRecipe, AssetSlice, RecipeReply } from "./types";

/** The insets the legacy's editor starts from (`AssetGenerator.tsx:735-776`). */
export const DEFAULT_SLICE: AssetSlice = { left: 64, top: 64, right: 64, bottom: 64 };

/** Everything the viewer's recipe box and its editor draw, for the asset that is selected. */
export interface RecipeView {
  projectId: string;
  assetId: string;
  /** The recorded recipe; null when the sidecar is absent (see `reason`). */
  recipe: AssetRecipe | null;
  /** Why there is no recipe, as the shell states it. */
  reason: string | null;
  /** Why the read or the write failed, readable, shown in one line. */
  error: string | null;
  /** A read is in the air. */
  loading: boolean;
  /** A slice write is in the air, whichever asset it names: the save button waits for its answer. */
  saving: boolean;
  /** What the four inputs hold: whole, never negative. */
  slice: AssetSlice;
}

export const recipeView = signal<RecipeView | null>(null);

/** The selection the box should describe. */
let wanted: { projectId: string; assetId: string } | null = null;
/** The asset a read is in the air for, so no second read starts. */
let reading: string | null = null;
/** The asset a slice write is in the air for. */
let writing: string | null = null;
let connected = false;

/** `Math.max(0, Math.round(value))`, the shell's own rule (`recipe.rs`, `inset`). */
const whole = (value: unknown): number => {
  const n = typeof value === "number" ? value : Number(value);
  return Number.isFinite(n) ? Math.max(0, Math.trunc(n)) : 0;
};

const sliceOf = (value: unknown): AssetSlice => {
  const raw = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  return { left: whole(raw.left), top: whole(raw.top), right: whole(raw.right), bottom: whole(raw.bottom) };
};

/** The insets the editor starts with: the recorded ones, or the legacy's 64. */
const startSlice = (recipe: AssetRecipe | null): AssetSlice =>
  recipe !== null && recipe.slice !== undefined ? sliceOf(recipe.slice) : { ...DEFAULT_SLICE };

/**
 * Asks for the recipe of the selected asset. The same asset is never asked for twice, and a read
 * already in the air is left to land first: the latest selection is read when it does.
 */
export function requestRecipe(projectId: string | null, assetId: string | null): void {
  if (projectId === null || assetId === null) {
    wanted = null;
    reading = null;
    recipeView.set(null);
    return;
  }
  wanted = { projectId, assetId };
  const current = recipeView();
  if (
    current !== null &&
    current.projectId === projectId &&
    current.assetId === assetId &&
    !current.loading
  ) {
    return;
  }
  if (reading !== null) {
    // One read in the air already: the new selection waits for it, shown as pending, and the
    // answer resumes with the selection that is on screen.
    if (current === null || current.assetId !== assetId || !current.loading) {
      recipeView.set({
        projectId,
        assetId,
        recipe: null,
        reason: null,
        error: null,
        loading: true,
        // One write at a time, whichever asset it names.
        saving: writing !== null,
        slice: current !== null && current.assetId === assetId ? current.slice : { ...DEFAULT_SLICE },
      });
    }
    return;
  }
  postRead();
}

function postRead(): void {
  if (wanted === null) return;
  const { projectId, assetId } = wanted;
  reading = assetId;
  const before = recipeView();
  recipeView.set({
    projectId,
    assetId,
    recipe: null,
    reason: null,
    error: null,
    loading: true,
    saving: writing !== null,
    slice: before !== null && before.assetId === assetId ? before.slice : { ...DEFAULT_SLICE },
  });
  try {
    host.post("assets.recipe", { projectId, assetId });
  } catch {
    reading = null;
    recipeView.set({
      projectId,
      assetId,
      recipe: null,
      reason: null,
      error: t("panelNoHost"),
      loading: false,
      saving: false,
      slice: { ...DEFAULT_SLICE },
    });
  }
}

/** Clears the box when the panel is left unpinned (`onPanelLeave`). */
export function forgetRecipe(): void {
  wanted = null;
  reading = null;
  writing = null;
  recipeView.set(null);
}

/** One input of the 9-slice editor: digits only, whole, never negative. */
export function setSliceInset(key: keyof AssetSlice, text: string): void {
  const view = recipeView();
  if (view === null) return;
  const digits = text.replace(/[^0-9]/g, "");
  const value = digits === "" ? 0 : Math.min(Number(digits), Number.MAX_SAFE_INTEGER);
  recipeView.set({ ...view, slice: { ...view.slice, [key]: whole(value) }, error: null });
}

/** Writes the four insets; the answer is the recipe the shell stored. */
export function saveSlice(projectId: string, assetId: string, slice: AssetSlice): void {
  if (writing !== null) return;
  const view = recipeView();
  if (view === null || view.assetId !== assetId || view.loading) return;
  const next = sliceOf(slice);
  writing = assetId;
  recipeView.set({ ...view, slice: next, saving: true, error: null });
  try {
    host.post("assets.slice.set", { projectId, assetId, slice: next });
  } catch {
    if (writing === assetId) writing = null;
    recipeView.set({ ...view, slice: next, saving: false, error: t("panelNoHost") });
  }
}

/** Applies `assets.recipe`; a reply for an asset the person already left is dropped. */
export function applyRecipeReply(data: RecipeReply | null | undefined): void {
  const assetId = typeof data?.assetId === "string" ? data.assetId : "";
  if (reading === assetId) reading = null;
  if (wanted === null) return;
  if (assetId !== wanted.assetId) {
    // The selection moved while this read was in the air: read the one on screen, once.
    const current = recipeView();
    const covered =
      current !== null &&
      current.projectId === wanted.projectId &&
      current.assetId === wanted.assetId &&
      !current.loading;
    if (!covered && reading === null) postRead();
    return;
  }
  const current = recipeView();
  if (current === null || current.assetId !== assetId) return;
  const reason = typeof data?.reason === "string" && data.reason !== "" ? data.reason : null;
  const recipe = data?.recipe !== undefined && data.recipe !== null ? data.recipe : null;
  recipeView.set({
    ...current,
    recipe,
    reason,
    error: recipe === null && reason === null ? t("work.error") : null,
    loading: false,
    slice: startSlice(recipe),
  });
}

/** Applies `assets.slice`: the recipe the shell wrote, or why it could not. */
export function applySliceReply(data: RecipeReply | null | undefined): void {
  const assetId = typeof data?.assetId === "string" ? data.assetId : "";
  const mine = writing === assetId;
  if (mine) writing = null;
  const current = recipeView();
  if (current === null) return;
  if (current.assetId !== assetId) {
    // A write that named another asset ended: the editor on screen only loses its wait.
    if (mine && current.saving) recipeView.set({ ...current, saving: false });
    return;
  }
  const error = typeof data?.error === "string" && data.error !== "" ? data.error : null;
  if (error !== null) {
    recipeView.set({ ...current, saving: false, error });
    return;
  }
  const recipe = data?.recipe !== undefined && data.recipe !== null ? data.recipe : null;
  recipeView.set({
    ...current,
    recipe: recipe ?? current.recipe,
    reason: recipe === null ? current.reason : null,
    saving: false,
    error: null,
    slice: recipe !== null ? startSlice(recipe) : current.slice,
  });
}

/** Listens for both answers. Call once from the root. */
export function connectRecipe(): void {
  if (connected) return;
  connected = true;
  host.on<RecipeReply>("assets.recipe", applyRecipeReply);
  host.on<RecipeReply>("assets.slice", applySliceReply);
}

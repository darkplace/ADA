import { computed } from "nsh";
import { isCustomProvider, providerId, settings as document, snapshot as state } from "../../store";

// A refresh bumps the revision even if this data did not change. JSX lists
// remount if they receive new equivalent objects on every event.
const equals = <T,>(before: T, after: T): boolean => JSON.stringify(before) === JSON.stringify(after);

export const settings = computed(() => document(), { equals });
export const snapshot = computed(() => {
  const s = state();
  return {
    providers: s.providers,
    selectedProvider: s.selectedProvider,
    selectedModel: s.selectedModel,
    choices: s.choices,
    keyringStatus: s.keyringStatus,
    modelEfforts: s.modelEfforts,
    modelContexts: s.modelContexts,
  };
}, { equals });
export const currentProvider = computed(() => snapshot().providers.find((p) => p.id === providerId()) ?? null);
export const orderedProviders = computed(() => snapshot().providers.slice(), { equals });
export const builtinProviders = computed(
  () => orderedProviders().filter((p) => !isCustomProvider(p)),
  { equals },
);
export const customSnapshotProviders = computed(
  () => orderedProviders().filter(isCustomProvider),
  { equals },
);

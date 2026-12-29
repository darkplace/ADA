/**
 * The asset ids the media library has asked `media.bytes` for. The slice preview listens to the same
 * reply event and must not treat an answer it did not ask for as a selection that moved: it checks
 * this set and leaves those replies to the library cache. A module of its own, with no imports, so
 * `library.ts` and `slice-preview.ts` never import each other.
 */
export const libraryReads = new Set<string>();

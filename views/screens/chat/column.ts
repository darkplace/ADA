/** Shared horizontal padding for the transcript, footer, cards and composer column. */
export const CONTENT_COLUMN_PADDING = "px-6";

/** One content column for every stacked block of the task view: centred reading width, or the full frame in wide chat. */
export const contentColumnClass = (wide: boolean): string => (wide ? "w-full" : "mx-auto w-full max-w-4xl");

/** The shared content column plus its shared horizontal padding. */
export const contentColumn = (wide: boolean): string => `${contentColumnClass(wide)} ${CONTENT_COLUMN_PADDING}`;

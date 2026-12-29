// The data panels of the dock live in their own files (`Log`, `Usage`, `System`); this module is
// the one place `panel-defs.tsx` and the Builder import them and the shared declaration from.
export { Section } from "../../ui/kit";
export { Log } from "./Log";
export { System } from "./System";
export { Usage } from "./Usage";

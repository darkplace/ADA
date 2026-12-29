/** Line-limited incremental emulation; it does not implement xterm positioning. */
export const MAX_LINES = 2000;
export type Color = "foreground" | "muted-foreground" | "primary" | "success" | "warning" | "destructive";
export interface Span { text: string; color: Color; background: Color | null; bold: boolean }
export interface AnsiState {
  lines: Span[][];
  column: number;
  color: Color;
  background: Color | null;
  bold: boolean;
  pending: string;
}
export const emptyAnsi = (): AnsiState => ({ lines: [[]], column: 0, color: "foreground", background: null, bold: false, pending: "" });
const palette: Color[] = ["muted-foreground", "destructive", "success", "warning", "primary", "primary", "primary", "foreground"];
export const plainText = (state: AnsiState): string => state.lines.map((line) => line.map((span) => span.text).join("")).join("\n");

/** Returns a new state; keeps split escapes across PTY events. */
export function feed(previous: AnsiState, chunk: string): AnsiState {
  const state = { ...previous, lines: previous.lines.slice(), pending: "" };
  let cells: Span[] = previous.lines[previous.lines.length - 1]!.flatMap((s) => Array.from(s.text, (text) => ({ ...s, text })));
  const blank = (): Span => ({ text: " ", color: state.color, background: state.background, bold: state.bold });
  const save = () => {
    const spans: Span[] = [];
    for (const cell of cells) {
      const last = spans[spans.length - 1];
      if (last && last.color === cell.color && last.background === cell.background && last.bold === cell.bold) last.text += cell.text;
      else spans.push({ ...cell });
    }
    state.lines[state.lines.length - 1] = spans;
  };
  const data = previous.pending + chunk;
  for (let i = 0; i < data.length;) {
    const ch = String.fromCodePoint(data.codePointAt(i)!);
    if (ch === "\x1b") {
      const rest = data.slice(i);
      if (rest.length === 1) { state.pending = rest; break; }
      if (rest[1] === "[") {
        const match = /^\x1b\[([0-?]*)([ -/]*)([@-~])/.exec(rest);
        if (!match) {
          if (/^\x1b\[[0-?]*[ -/]*$/.test(rest)) { state.pending = rest; break; }
          i += 2; continue;
        }
        const codes = match[1]!.split(";").map((n) => Number(n || "0"));
        if (/^[0-9;]*$/.test(match[1]!) && match[2] === "") {
          if (match[3] === "m") for (const n of codes) {
            if (n === 0) { state.color = "foreground"; state.background = null; state.bold = false; }
            else if (n === 1 || n === 22) state.bold = n === 1;
            else if (n === 39) state.color = "foreground";
            else if (n === 49) state.background = null;
            else if (n >= 30 && n <= 37) state.color = palette[n - 30]!;
            else if (n >= 90 && n <= 97) state.color = palette[n - 90]!;
            else if (n >= 40 && n <= 47) state.background = palette[n - 40]!;
            else if (n >= 100 && n <= 107) state.background = palette[n - 100]!;
          }
          else if (match[3] === "K") {
            if (codes[0] === 0) cells = cells.slice(0, state.column);
            else if (codes[0] === 1) {
              while (cells.length <= state.column) cells.push(blank());
              for (let c = 0; c <= state.column; c++) cells[c] = blank();
            } else if (codes[0] === 2) cells = [];
          } else if (match[3] === "J" && codes[0] === 2) { state.lines = [[]]; cells = []; }
        }
        i += match[0].length; continue;
      }
      if (rest[1] === "]") {
        const end = /\x07|\x1b\\/.exec(rest.slice(2));
        if (!end) { state.pending = rest; break; }
        i += 2 + end.index + end[0].length; continue;
      }
      if (rest[1] === "(" || rest[1] === ")") {
        if (rest.length < 3) { state.pending = rest; break; }
        i += 3; continue;
      }
      i += 2; continue;
    }
    i += ch.length;
    if (ch === "\r") state.column = 0;
    else if (ch === "\b") state.column = Math.max(0, state.column - 1);
    else if (ch === "\t") state.column += 8 - state.column % 8;
    else if (ch === "\n") { save(); state.lines.push([]); cells = []; state.column = 0; }
    else if (ch >= " " && ch !== "\x7f") {
      while (cells.length < state.column) cells.push(blank());
      cells[state.column++] = { ...blank(), text: ch };
    }
  }
  save();
  state.lines = state.lines.slice(-MAX_LINES);
  return state;
}

/** NSH delivers only text, Enter and Backspace; shortcuts are not synthesized. */
export function terminalKey(key: string): string {
  if (key === "Enter") return "\r";
  if (key === "Backspace") return "\x7f";
  if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Escape", "Tab", "Delete", "Control", "Ctrl", "Alt", "Meta", "Shift"].includes(key) || /^F\d+$/.test(key)) return "";
  return /[\x00-\x1f\x7f]/.test(key) ? "" : key;
}

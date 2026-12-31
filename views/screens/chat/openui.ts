/*
  OpenUI Lang, the subset the chat draws as native blocks.

  A program is a list of statements, `name = Component(args)`, and a mandatory `root`. Values are
  strings, numbers, booleans, arrays, objects, component calls and references to another statement.
  Arguments are positional, as the spec gives them, and may also be named (`text: "..."`).

  The components are the legacy's 18: Stack, Card, Text, Badge, Callout, Stat, Progress, KeyValue,
  Table, DataTable and Code draw content; Form, FormControl, Input, Select, SelectItem, Buttons and
  Button draw the fields and buttons whose state belongs to the message. `Query` is not a component:
  its statement asks a view tool and its name holds the output (`status.state`).

  No dependency: the parser is the views' own, as the legacy validates in the client.
*/

/** A string that is shown as it is; numbers become text where the spec asks for a string. */
type Shown = string;

/** The tones the legacy's badges and callouts accept. */
export type OpenUITone = "neutral" | "info" | "success" | "warning" | "error";

/** What pressing a button does (the legacy `ActionExpression`). */
export type OpenUIAction = { kind: "continue"; message: Shown } | { kind: "openUrl"; url: Shown };

/** One labelled control inside a Form. The value lives in the message's context, by field name. */
export type OpenUIField =
  | { kind: "input"; name: Shown; placeholder: Shown; numeric: boolean; initial: Shown }
  | { kind: "select"; name: Shown; placeholder: Shown; options: { value: Shown; label: Shown }[]; initial: Shown };

/** One control of a form: the field and the label above it. */
export interface OpenUIFieldNode {
  label: Shown;
  field: OpenUIField;
}

/** One button of a form: its label, its action and the legacy's variant. */
export interface OpenUIButtonNode {
  label: Shown;
  action: OpenUIAction;
  variant: "primary" | "secondary";
}

/** A validated program, ready to draw. It is immutable: the renderer never re-validates. */
export type OpenUIViewNode =
  | { kind: "stack"; direction: "column" | "row"; gap: "sm" | "md" | "lg"; children: OpenUIViewNode[] }
  | { kind: "card"; title: Shown; description: Shown; children: OpenUIViewNode[] }
  | { kind: "text"; text: Shown; tone: "default" | "muted" | "strong" }
  | { kind: "badge"; label: Shown; tone: OpenUITone }
  | { kind: "callout"; tone: OpenUITone; title: Shown; text: Shown }
  | { kind: "stat"; label: Shown; value: Shown; delta: Shown }
  | { kind: "progress"; label: Shown; value: number; max: number }
  | { kind: "keyvalue"; items: { label: Shown; value: Shown }[] }
  | { kind: "table"; columns: Shown[]; rows: Shown[][] }
  | { kind: "code"; text: Shown; language: Shown }
  | { kind: "form"; name: Shown; fields: OpenUIFieldNode[]; buttons: OpenUIButtonNode[] };

/** One question a program asks a view tool: the statement that holds its output and the tool. */
export interface OpenUIQueryPlan {
  name: string;
  tool: string;
}

/** A syntax, type or unsupported-component problem. The message falls back to Markdown. */
export class OpenUIError extends Error {}

// ---- detection and transport ---------------------------------------------------------------

/** The legacy's test: a program plain (`root =`) or behind the transport sentinel. */
export const OPENUI_PREFIX = /^\s*(?:root\s*=|\]\]>openui:)/;

export function isOpenUI(text: string): boolean {
  return OPENUI_PREFIX.test(text);
}

/**
 * The program itself, with the transport sentinel and its header line removed when present. A body
 * without a sentinel is returned unchanged. This is also the text a failed program shows as
 * Markdown, so the person never reads the wire marker.
 */
export function openUIProgram(text: string): string {
  const lead = /^\s*/.exec(text)?.[0].length ?? 0;
  const rest = text.slice(lead);
  const marker = "]]>openui:";
  if (!rest.startsWith(marker)) return text;
  const cut = (program: string): string => {
    const at = program.search(/\]\]>openui:(?:end|context)/);
    return (at < 0 ? program : program.slice(0, at)).trimEnd();
  };
  const after = rest.slice(marker.length);
  const newline = after.indexOf("\n");
  if (newline < 0) return cut(after.trim().replace(/^(?:content|context|end)\b\s*/, ""));
  const head = after.slice(0, newline).trim();
  const tail = after.slice(newline + 1);
  if (head === "end") return "";
  if (head === "" || head === "content" || head === "context") return cut(tail);
  const inline = head.replace(/^(?:content|context)\b\s*/, "");
  return cut(inline === "" ? tail : `${inline}\n${tail}`);
}

/**
 * Parses and validates a body. `null` means "not a program, or not one this build can draw".
 * `data` is what the program's `Query` statements hold now, by statement name; a query with no
 * entry there draws its own `defaults`, as the legacy draws them while the call runs.
 */
export function openUIView(text: string, data: Record<string, unknown> = {}): OpenUIViewNode | null {
  try {
    return buildOpenUI(parseOpenUI(openUIProgram(text)), data);
  } catch {
    return null;
  }
}

/**
 * The view tools a program asks for, in source order, each with the statement name that holds its
 * output. A program this build cannot read asks for nothing: it falls back to Markdown as a whole.
 */
export function openUIQueries(text: string): OpenUIQueryPlan[] {
  try {
    return collectQueries(parseOpenUI(openUIProgram(text)));
  } catch {
    return [];
  }
}

// ---- syntax --------------------------------------------------------------------------------

type Value =
  | { kind: "literal"; value: string | number | boolean | null }
  | { kind: "array"; items: Value[] }
  | { kind: "object"; entries: { key: string; value: Value }[] }
  | { kind: "call"; name: string; args: Arg[] }
  /** An `@Step(args)` action, the language's other form of the legacy JSON action object. */
  | { kind: "step"; name: string; args: Arg[] }
  /** What a `Query` statement holds right now: its answer, or its defaults while it travels. */
  | { kind: "data"; value: unknown }
  | { kind: "ref"; path: string[] };

type Arg = { named: false; value: Value } | { named: true; name: string; value: Value };

const literal = (value: string | number | boolean | null): Value => ({ kind: "literal", value });

const isDigit = (ch: string): boolean => ch >= "0" && ch <= "9";

const isNameStart = (ch: string): boolean => /[A-Za-z_]/.test(ch);

const isName = (ch: string): boolean => /[A-Za-z0-9_]/.test(ch);

class Reader {
  private at = 0;

  constructor(private readonly src: string) {}

  /** Statements in source order; duplicate names are an error. */
  program(): Map<string, Value> {
    const statements = new Map<string, Value>();
    this.skip();
    while (this.at < this.src.length) {
      const name = this.name();
      this.skip();
      this.expect("=");
      const value = this.value();
      if (statements.has(name)) this.fail(`duplicate statement ${name}`);
      statements.set(name, value);
      this.skip();
    }
    return statements;
  }

  /** Whitespace, line comments (`//`) and block comments; the language's only trivia. */
  private skip(): void {
    for (;;) {
      while (this.at < this.src.length && /\s/.test(this.src[this.at] as string)) this.at += 1;
      if (this.src.startsWith("//", this.at)) {
        const end = this.src.indexOf("\n", this.at);
        this.at = end < 0 ? this.src.length : end + 1;
        continue;
      }
      if (this.src.startsWith("/*", this.at)) {
        const end = this.src.indexOf("*/", this.at + 2);
        if (end < 0) this.fail("unterminated comment");
        this.at = end + 2;
        continue;
      }
      return;
    }
  }

  private peek(): string {
    return this.src[this.at] ?? "";
  }

  private expect(ch: string): void {
    if (this.peek() !== ch) this.fail(`expected ${ch}`);
    this.at += 1;
  }

  private fail(what: string): never {
    throw new OpenUIError(`${what} at ${this.at}`);
  }

  private name(): string {
    if (!isNameStart(this.peek())) this.fail("expected a name");
    const start = this.at;
    this.at += 1;
    while (isName(this.peek())) this.at += 1;
    return this.src.slice(start, this.at);
  }

  private value(): Value {
    this.skip();
    const ch = this.peek();
    if (ch === '"') return literal(this.string());
    if (ch === "[") return this.array();
    if (ch === "{") return this.object();
    if (ch === "-" || isDigit(ch)) return literal(this.number());
    if (ch === "$") {
      this.at += 1;
      return { kind: "ref", path: [this.name()] };
    }
    if (ch === "@") {
      this.at += 1;
      return this.step(this.name());
    }
    if (!isNameStart(ch)) this.fail("expected a value");
    const name = this.name();
    this.skip();
    if (this.peek() === "(") return this.call(name);
    if (name === "true") return literal(true);
    if (name === "false") return literal(false);
    if (name === "null") return literal(null);
    const path = [name];
    while (this.peek() === ".") {
      this.at += 1;
      path.push(this.name());
      this.skip();
    }
    return { kind: "ref", path };
  }

  private string(): string {
    this.expect('"');
    let out = "";
    for (;;) {
      if (this.at >= this.src.length) this.fail("unterminated string");
      const ch = this.src[this.at] as string;
      this.at += 1;
      if (ch === '"') return out;
      if (ch !== "\\") {
        if (ch === "\n" || ch === "\r") this.fail("a raw line break in a string");
        out += ch;
        continue;
      }
      const esc = this.src[this.at];
      this.at += 1;
      if (esc === undefined) this.fail("unterminated escape");
      if (esc === "u") {
        const hex = this.src.slice(this.at, this.at + 4);
        if (!/^[0-9a-fA-F]{4}$/.test(hex)) this.fail("a bad unicode escape");
        out += String.fromCharCode(Number.parseInt(hex, 16));
        this.at += 4;
        continue;
      }
      out +=
        esc === "n" ? "\n" : esc === "r" ? "\r" : esc === "t" ? "\t" : esc === "b" ? "\b" : esc === "f" ? "\f" : esc;
    }
  }

  private number(): number {
    const start = this.at;
    if (this.peek() === "-") this.at += 1;
    if (!isDigit(this.peek())) this.fail("expected a number");
    while (isDigit(this.peek())) this.at += 1;
    if (this.peek() === ".") {
      this.at += 1;
      if (!isDigit(this.peek())) this.fail("expected a fraction");
      while (isDigit(this.peek())) this.at += 1;
    }
    if (this.peek() === "e" || this.peek() === "E") {
      this.at += 1;
      if (this.peek() === "+" || this.peek() === "-") this.at += 1;
      if (!isDigit(this.peek())) this.fail("expected an exponent");
      while (isDigit(this.peek())) this.at += 1;
    }
    const number = Number(this.src.slice(start, this.at));
    if (!Number.isFinite(number)) this.fail("a number out of range");
    return number;
  }

  private array(): Value {
    this.expect("[");
    const items: Value[] = [];
    this.skip();
    if (this.peek() === "]") {
      this.at += 1;
      return { kind: "array", items };
    }
    for (;;) {
      items.push(this.value());
      this.skip();
      if (this.peek() === ",") {
        this.at += 1;
        this.skip();
        if (this.peek() === "]") {
          this.at += 1;
          return { kind: "array", items };
        }
        continue;
      }
      if (this.peek() === "]") {
        this.at += 1;
        return { kind: "array", items };
      }
      this.fail("expected , or ]");
    }
  }

  private object(): Value {
    this.expect("{");
    const entries: { key: string; value: Value }[] = [];
    this.skip();
    if (this.peek() === "}") {
      this.at += 1;
      return { kind: "object", entries };
    }
    for (;;) {
      this.skip();
      const key = this.peek() === '"' ? this.string() : this.name();
      this.skip();
      this.expect(":");
      entries.push({ key, value: this.value() });
      this.skip();
      if (this.peek() === ",") {
        this.at += 1;
        this.skip();
        if (this.peek() === "}") {
          this.at += 1;
          return { kind: "object", entries };
        }
        continue;
      }
      if (this.peek() === "}") {
        this.at += 1;
        return { kind: "object", entries };
      }
      this.fail("expected , or }");
    }
  }

  private call(name: string): Value {
    return { kind: "call", name, args: this.args() };
  }

  private step(name: string): Value {
    this.skip();
    return { kind: "step", name, args: this.args() };
  }

  /** The arguments of a call, in order, each plain (`v`) or named (`k: v`). */
  private args(): Arg[] {
    this.expect("(");
    const args: Arg[] = [];
    this.skip();
    if (this.peek() === ")") {
      this.at += 1;
      return args;
    }
    for (;;) {
      this.skip();
      let named: string | null = null;
      if (isNameStart(this.peek())) {
        const mark = this.at;
        const candidate = this.name();
        this.skip();
        if (this.peek() === ":") {
          this.at += 1;
          named = candidate;
        } else {
          this.at = mark;
        }
      }
      const value = this.value();
      args.push(named === null ? { named: false, value } : { named: true, name: named, value });
      this.skip();
      if (this.peek() === ",") {
        this.at += 1;
        this.skip();
        if (this.peek() === ")") {
          this.at += 1;
          return args;
        }
        continue;
      }
      if (this.peek() === ")") {
        this.at += 1;
        return args;
      }
      this.fail("expected , or )");
    }
  }
}

const CLOSER_OPEN: Record<string, string> = { ")": "(", "]": "[", "}": "{" };

/**
 * Drops a closing delimiter that matches no opener still on the stack. The model's common typo
 * leaves an extra `]` after a completed array (`Stack([Card(...)]])`); every component,
 * argument and tone is still validated strictly by the parser and builder afterwards.
 */
function stripStrayClosers(source: string): string {
  const out: string[] = [];
  const open: string[] = [];
  let at = 0;
  while (at < source.length) {
    const ch = source[at] as string;
    if (ch === '"') {
      out.push(ch);
      at += 1;
      while (at < source.length) {
        const c = source[at] as string;
        out.push(c);
        at += 1;
        if (c === "\\") {
          if (at < source.length) {
            out.push(source[at] as string);
            at += 1;
          }
          continue;
        }
        if (c === '"') break;
      }
      continue;
    }
    if (ch === "/" && source[at + 1] === "/") {
      const end = source.indexOf("\n", at);
      const stop = end < 0 ? source.length : end + 1;
      out.push(source.slice(at, stop));
      at = stop;
      continue;
    }
    if (ch === "/" && source[at + 1] === "*") {
      const end = source.indexOf("*/", at + 2);
      const stop = end < 0 ? source.length : end + 2;
      out.push(source.slice(at, stop));
      at = stop;
      continue;
    }
    const closer = CLOSER_OPEN[ch];
    if (closer !== undefined) {
      if (open[open.length - 1] === closer) {
        open.pop();
        out.push(ch);
      }
      at += 1;
      continue;
    }
    if (ch === "(" || ch === "[" || ch === "{") open.push(ch);
    out.push(ch);
    at += 1;
  }
  return out.join("");
}

/** The statements of a program. Throws `OpenUIError` on anything it does not read. */
function parseOpenUI(source: string): Map<string, Value> {
  const statements = new Reader(stripStrayClosers(source)).program();
  if (!statements.has("root")) throw new OpenUIError("missing root");
  return statements;
}

// ---- validation ----------------------------------------------------------------------------

const TONES: readonly OpenUITone[] = ["neutral", "info", "success", "warning", "error"];
const TEXT_TONES = ["default", "muted", "strong"] as const;
const STACK_DIRECTIONS = ["column", "row"] as const;
const STACK_GAPS = ["sm", "md", "lg"] as const;

/** What a Stack contains: the legacy's union. */
const STACK_CHILDREN = new Set(["Card", "Text", "Badge", "Callout", "Stat", "Progress", "KeyValue", "Table", "DataTable", "Code", "Form"]);
/** What a Card contains. */
const CARD_CHILDREN = new Set(["Text", "Badge", "Callout", "Stat", "Progress", "KeyValue", "Table", "DataTable", "Code", "Form"]);

/**
 * Components the model may name and this build cannot draw. The view tools this host answers are
 * read-only (`task_snapshot`, `project_tasks`), so a `Mutation` has nothing to run: a program that
 * asks for one falls back to Markdown as a whole, like an unknown component.
 */
const UNSUPPORTED = new Set(["Mutation"]);

/** The steps of an action this build can run, by their name in the language. */
const STEPS = ["ToAssistant", "OpenUrl"] as const;
/** The legacy's action types, as the JSON form of `ActionExpression` spells them. */
const ACTION_TYPES = ["continue_conversation", "open_url"] as const;

const MAX_DEPTH = 64;
const MAX_REFS = 64;

/** One key of a Query's output; a key the answer does not carry reads empty, never as an error. */
function read(value: unknown, key: string): unknown {
  if (value === null || typeof value !== "object") throw new OpenUIError("property access on a value that has none");
  const record = value as Record<string, unknown>;
  return Object.prototype.hasOwnProperty.call(record, key) ? record[key] : "";
}

class Builder {
  /**
   * `data` is what each `Query` statement holds now, by statement name. A query with no entry
   * there draws its own defaults: the shape the model gave, as the legacy draws it while the call
   * runs.
   */
  constructor(
    private readonly statements: Map<string, Value>,
    private readonly data: Record<string, unknown> = {},
  ) {}

  /** What a `Query` statement holds now, or the defaults it declared. */
  private queryValue(name: string, call: Extract<Value, { kind: "call" }>): Value {
    if (Object.prototype.hasOwnProperty.call(this.data, name)) return { kind: "data", value: this.data[name] };
    const defaults = call.args[2];
    return { kind: "data", value: defaults === undefined ? null : this.resolve(defaults.value) };
  }

  /** A statement's value, following references to the value they name. */
  private deref(value: Value): Value {
    let current = value;
    let hops = 0;
    while (current.kind === "ref") {
      if (hops > MAX_REFS) throw new OpenUIError("reference cycle");
      hops += 1;
      const path = current.path;
      const name = path[0] as string;
      const next = this.statements.get(name);
      if (next === undefined) throw new OpenUIError("unknown reference");
      let found: Value = next.kind === "call" && next.name === "Query" ? this.queryValue(name, next) : next;
      // `name.property` reads a Query's output by key; no other statement has properties.
      for (const key of path.slice(1)) {
        if (found.kind !== "data") throw new OpenUIError("property access needs a Query");
        found = { kind: "data", value: read(found.value, key) };
      }
      current = found;
    }
    return current;
  }

  /** A plain value: what a prop or an object entry resolves to. */
  private resolve(value: Value, depth = 0): unknown {
    if (depth > MAX_DEPTH) throw new OpenUIError("too deep");
    const found = this.deref(value);
    switch (found.kind) {
      case "literal":
        return found.value;
      case "data":
        return found.value;
      case "array":
        return found.items.map((item) => this.resolve(item, depth + 1));
      case "object": {
        const out: Record<string, unknown> = {};
        for (const entry of found.entries) out[entry.key] = this.resolve(entry.value, depth + 1);
        return out;
      }
      case "call":
        throw new OpenUIError("a component is not a value");
      case "step":
        throw new OpenUIError("an action is not a value");
    }
  }

  node(value: Value, depth = 0): OpenUIViewNode {
    if (depth > MAX_DEPTH) throw new OpenUIError("too deep");
    const call = this.deref(value);
    if (call.kind !== "call") throw new OpenUIError("expected a component");
    if (UNSUPPORTED.has(call.name)) throw new OpenUIError(`component ${call.name} cannot be drawn here`);
    switch (call.name) {
      case "Stack":
        return this.stack(call, depth);
      case "Card":
        return this.card(call, depth);
      case "Text":
        return this.textBlock(call);
      case "Badge":
        return this.badge(call);
      case "Callout":
        return this.callout(call);
      case "Stat":
        return this.stat(call);
      case "Progress":
        return this.progress(call);
      case "KeyValue":
        return this.keyValue(call);
      case "Table":
        return this.table(call);
      case "DataTable":
        return this.dataTable(call);
      case "Code":
        return this.code(call);
      case "Form":
        return this.form(call, depth);
      default:
        throw new OpenUIError(`unknown component ${call.name}`);
    }
  }

  /** The children a container draws: component calls, resolved one by one (never as plain values). */
  private children(source: Value | undefined, allowed: Set<string>, depth: number): OpenUIViewNode[] {
    const value = this.deref(this.source(source, "children"));
    if (value.kind !== "array") throw new OpenUIError("children is not an array");
    return value.items.map((item) => {
      const child = this.deref(item);
      if (child.kind !== "call") throw new OpenUIError("a child is not a component");
      if (!allowed.has(child.name)) throw new OpenUIError(`${child.name} is not a child here`);
      return this.node(child, depth + 1);
    });
  }

  private stack(call: Extract<Value, { kind: "call" }>, depth: number): OpenUIViewNode {
    const bound = this.bind(call, ["children", "direction", "gap"]);
    return {
      kind: "stack",
      direction: this.oneOf(bound, "direction", STACK_DIRECTIONS, "column"),
      gap: this.oneOf(bound, "gap", STACK_GAPS, "md"),
      children: this.children(bound.children, STACK_CHILDREN, depth),
    };
  }

  private card(call: Extract<Value, { kind: "call" }>, depth: number): OpenUIViewNode {
    const bound = this.bind(call, ["title", "children", "description"]);
    return {
      kind: "card",
      title: this.text(this.resolve(this.need(bound, "title")), "title"),
      description: bound.description === undefined ? "" : this.text(this.resolve(bound.description), "description"),
      children: this.children(bound.children, CARD_CHILDREN, depth),
    };
  }

  private source(value: Value | undefined, name: string): Value {
    if (value === undefined) throw new OpenUIError(`missing ${name}`);
    return value;
  }

  private textBlock(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["text", "tone"]);
    return {
      kind: "text",
      text: this.text(this.resolve(this.need(bound, "text")), "text"),
      tone: this.oneOf(bound, "tone", TEXT_TONES, "default"),
    };
  }

  private badge(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["label", "tone"]);
    return {
      kind: "badge",
      label: this.text(this.resolve(this.need(bound, "label")), "label"),
      tone: this.oneOf(bound, "tone", TONES, "neutral"),
    };
  }

  private callout(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["tone", "title", "text"]);
    return {
      kind: "callout",
      tone: this.oneOf(bound, "tone", TONES, "info"),
      title: bound.title === undefined ? "" : this.text(this.resolve(bound.title), "title"),
      text: this.text(this.resolve(this.need(bound, "text")), "text"),
    };
  }

  private stat(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["label", "value", "delta"]);
    return {
      kind: "stat",
      label: this.text(this.resolve(this.need(bound, "label")), "label"),
      value: this.text(this.resolve(this.need(bound, "value")), "value"),
      delta: bound.delta === undefined ? "" : this.text(this.resolve(bound.delta), "delta"),
    };
  }

  private progress(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["label", "value", "max"]);
    const value = this.number(this.resolve(this.need(bound, "value")), "value");
    const max = bound.max === undefined ? 100 : this.number(this.resolve(bound.max), "max");
    return {
      kind: "progress",
      label: this.text(this.resolve(this.need(bound, "label")), "label"),
      value,
      max: max > 0 ? max : 100,
    };
  }

  private keyValue(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["items"]);
    const items = this.array(this.resolve(this.need(bound, "items")), "items");
    return {
      kind: "keyvalue",
      items: items.map((item) => {
        if (item === null || typeof item !== "object" || Array.isArray(item)) throw new OpenUIError("a KeyValue item is not an object");
        const record = item as Record<string, unknown>;
        return {
          label: this.text(record.label, "label"),
          value: this.text(record.value, "value"),
        };
      }),
    };
  }

  private table(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["columns", "rows"]);
    const columns = this.array(this.resolve(this.need(bound, "columns")), "columns").map((column) => this.text(column, "column"));
    const rows = this.array(this.resolve(this.need(bound, "rows")), "rows").map((row) => {
      if (!Array.isArray(row)) throw new OpenUIError("a table row is not an array");
      return columns.map((_, index) => {
        const cell = row[index];
        return cell === undefined || cell === null ? "" : this.text(cell, "cell");
      });
    });
    return { kind: "table", columns, rows };
  }

  private dataTable(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["columns", "rows"]);
    const columns = this.array(this.resolve(this.need(bound, "columns")), "columns").map((column) => this.text(column, "column"));
    const rows = this.array(this.resolve(this.need(bound, "rows")), "rows").map((row) => {
      if (row === null || typeof row !== "object" || Array.isArray(row)) throw new OpenUIError("a DataTable row is not an object");
      const record = row as Record<string, unknown>;
      return columns.map((column) => {
        const cell = record[column];
        return cell === undefined || cell === null ? "" : this.text(cell, "cell");
      });
    });
    return { kind: "table", columns, rows };
  }

  private code(call: Extract<Value, { kind: "call" }>): OpenUIViewNode {
    const bound = this.bind(call, ["text", "language"]);
    return {
      kind: "code",
      text: this.text(this.resolve(this.need(bound, "text")), "text"),
      language: bound.language === undefined ? "" : this.text(this.resolve(bound.language), "language"),
    };
  }

  private form(call: Extract<Value, { kind: "call" }>, depth: number): OpenUIViewNode {
    const bound = this.bind(call, ["name", "buttons", "fields"]);
    if (depth > MAX_DEPTH) throw new OpenUIError("too deep");
    const fields = this.calls(this.need(bound, "fields"), "fields").map((field) => this.field(field));
    const buttons = this.buttons(this.need(bound, "buttons"));
    return {
      kind: "form",
      name: this.text(this.resolve(this.need(bound, "name")), "name"),
      fields,
      buttons,
    };
  }

  /** One `FormControl`: its label and the field under it. */
  private field(call: Extract<Value, { kind: "call" }>): OpenUIFieldNode {
    if (call.name !== "FormControl") throw new OpenUIError("a Form holds FormControl children");
    const bound = this.bind(call, ["label", "field"]);
    const control = this.deref(this.need(bound, "field"));
    if (control.kind !== "call") throw new OpenUIError("a FormControl holds no field");
    return {
      label: this.text(this.resolve(this.need(bound, "label")), "label"),
      field: control.name === "Select" ? this.select(control) : this.input(control),
    };
  }

  /** The initial text of a `$binding`, which this build only keeps as the field's first value. */
  private initial(source: Value | undefined): string {
    if (source === undefined || source.kind === "ref") return "";
    const value = this.resolve(source);
    return typeof value === "string" ? value : "";
  }

  private input(call: Extract<Value, { kind: "call" }>): OpenUIField {
    if (call.name !== "Input") throw new OpenUIError("a FormControl holds an Input or a Select");
    // `rules` is the legacy's validation shape; the field keeps the value the person types.
    const bound = this.bind(call, ["name", "placeholder", "type", "rules", "value"]);
    return {
      kind: "input",
      name: this.text(this.resolve(this.need(bound, "name")), "name"),
      placeholder: bound.placeholder === undefined ? "" : this.text(this.resolve(bound.placeholder), "placeholder"),
      numeric: this.oneOf(bound, "type", ["text", "number"] as const, "text") === "number",
      initial: this.initial(bound.value),
    };
  }

  private select(call: Extract<Value, { kind: "call" }>): OpenUIField {
    const bound = this.bind(call, ["name", "items", "placeholder", "rules", "value"]);
    const options = this.calls(this.need(bound, "items"), "items").map((item) => {
      if (item.name !== "SelectItem") throw new OpenUIError("a Select holds SelectItem children");
      const itemBound = this.bind(item, ["value", "label"]);
      return {
        value: this.text(this.resolve(this.need(itemBound, "value")), "value"),
        label: this.text(this.resolve(this.need(itemBound, "label")), "label"),
      };
    });
    return {
      kind: "select",
      name: this.text(this.resolve(this.need(bound, "name")), "name"),
      placeholder: bound.placeholder === undefined ? "" : this.text(this.resolve(bound.placeholder), "placeholder"),
      options,
      initial: this.initial(bound.value),
    };
  }

  /** The buttons of a form: its `buttons` prop is one `Buttons` statement. */
  private buttons(source: Value): OpenUIButtonNode[] {
    const value = this.deref(source);
    if (value.kind !== "call" || value.name !== "Buttons") throw new OpenUIError("a Form holds a Buttons row");
    const bound = this.bind(value, ["buttons"]);
    return this.calls(this.need(bound, "buttons"), "buttons").map((button) => this.button(button));
  }

  private button(call: Extract<Value, { kind: "call" }>): OpenUIButtonNode {
    if (call.name !== "Button") throw new OpenUIError("a Buttons row holds Button children");
    const bound = this.bind(call, ["label", "action", "variant"]);
    const label = this.text(this.resolve(this.need(bound, "label")), "label");
    return {
      label,
      action: this.action(bound.action, label),
      variant: this.oneOf(bound, "variant", ["primary", "secondary"] as const, "primary"),
    };
  }

  /**
   * What a press does. A button without an action continues the conversation with its own label
   * (the legacy `userMessage`); `@ToAssistant("…")` sends the message it names, and both the step
   * form and the JSON object form of an action are read.
   */
  private action(source: Value | undefined, label: string): OpenUIAction {
    if (source === undefined) return { kind: "continue", message: label };
    const action = this.deref(source);
    if (action.kind === "step") {
      const name = STEPS.find((step) => step === action.name);
      if (name === undefined) throw new OpenUIError(`the action ${action.name} is not run here`);
      const first = action.args[0];
      if (first === undefined || first.named) throw new OpenUIError("an action without its argument");
      if (name === "OpenUrl") return { kind: "openUrl", url: this.text(this.resolve(first.value), "url") };
      // A step with no words of its own says what the button says, so the turn is never invisible.
      const message = this.text(this.resolve(first.value), "message");
      return { kind: "continue", message: message === "" ? label : message };
    }
    if (action.kind !== "object") throw new OpenUIError("an action is a step or an object");
    const entries = new Map(action.entries.map((entry) => [entry.key, entry.value]));
    const type = entries.get("type");
    const kind = type === undefined ? "continue_conversation" : this.text(this.resolve(type), "type");
    if (!(ACTION_TYPES as readonly string[]).includes(kind)) {
      throw new OpenUIError(`the action ${kind} is not run here`);
    }
    if (kind === "open_url") {
      const url = entries.get("url");
      return { kind: "openUrl", url: url === undefined ? "" : this.text(this.resolve(url), "url") };
    }
    // The JSON form names no message: the button's own words are what it says (legacy `userMessage`).
    return { kind: "continue", message: label };
  }

  /** A prop holding component calls: `[a, b]`, or a statement naming an array of them. */
  private calls(source: Value, name: string): Extract<Value, { kind: "call" }>[] {
    const value = this.deref(source);
    if (value.kind !== "array") throw new OpenUIError(`${name} is not an array`);
    return value.items.map((item) => {
      const child = this.deref(item);
      if (child.kind !== "call") throw new OpenUIError(`a ${name} entry is not a component`);
      return child;
    });
  }

  /**
   * The arguments in the order of the signature, with the named ones by name, never twice. A
   * positional argument skips what a named one already filled, so the two forms may be mixed.
   */
  private bind(call: Extract<Value, { kind: "call" }>, names: string[]): Record<string, Value> {
    const bound: Record<string, Value> = {};
    let next = 0;
    for (const arg of call.args) {
      if (arg.named) {
        if (!names.includes(arg.name)) throw new OpenUIError(`unknown argument ${arg.name}`);
        if (bound[arg.name] !== undefined) throw new OpenUIError(`argument ${arg.name} twice`);
        bound[arg.name] = arg.value;
        continue;
      }
      while (next < names.length && bound[names[next] as string] !== undefined) next += 1;
      if (next >= names.length) throw new OpenUIError("too many arguments");
      bound[names[next] as string] = arg.value;
      next += 1;
    }
    return bound;
  }

  private need(bound: Record<string, Value>, name: string): Value {
    const value = bound[name];
    if (value === undefined) throw new OpenUIError(`missing ${name}`);
    return value;
  }

  private array(value: unknown, name: string): unknown[] {
    if (!Array.isArray(value)) throw new OpenUIError(`${name} is not an array`);
    return value;
  }

  private text(value: unknown, name: string): string {
    if (typeof value === "string") return value;
    if (typeof value === "number") return String(value);
    throw new OpenUIError(`${name} is not text`);
  }

  private number(value: unknown, name: string): number {
    if (typeof value !== "number" || !Number.isFinite(value)) throw new OpenUIError(`${name} is not a number`);
    return value;
  }

  private oneOf<T extends string>(bound: Record<string, Value>, name: string, allowed: readonly T[], fallback: T): T {
    const value = bound[name];
    if (value === undefined) return fallback;
    const text = this.resolve(value);
    if (typeof text !== "string" || !(allowed as readonly string[]).includes(text)) {
      throw new OpenUIError(`${name} is not one of the allowed values`);
    }
    return text as T;
  }
}

/** A validated program's tree. Throws `OpenUIError` on anything a person should not see. */
function buildOpenUI(statements: Map<string, Value>, data: Record<string, unknown> = {}): OpenUIViewNode {
  if (!statements.has("root")) throw new OpenUIError("missing root");
  return new Builder(statements, data).node(statements.get("root") as Value);
}

/**
 * The view tools a program asks for: every `Query` statement reachable from `root`, in source
 * order, with the tool it names and the defaults it declared.
 */
function collectQueries(statements: Map<string, Value>): OpenUIQueryPlan[] {
  const plans: OpenUIQueryPlan[] = [];
  const seen = new Set<string>();
  const walk = (value: Value): void => {
    switch (value.kind) {
      case "ref":
        visit(value.path[0] as string);
        return;
      case "array":
        for (const item of value.items) walk(item);
        return;
      case "object":
        for (const entry of value.entries) walk(entry.value);
        return;
      case "call":
      case "step":
        for (const arg of value.args) walk(arg.value);
        return;
      default:
        return;
    }
  };
  const visit = (name: string): void => {
    if (seen.has(name)) return;
    seen.add(name);
    const statement = statements.get(name);
    if (statement === undefined) return;
    if (statement.kind === "call" && statement.name === "Query") {
      const tool = statement.args[0];
      if (tool === undefined || tool.named) return;
      const toolName = tool.value.kind === "literal" ? tool.value.value : null;
      if (typeof toolName !== "string") return;
      plans.push({ name, tool: toolName });
      return;
    }
    walk(statement);
  };
  const root = statements.get("root");
  if (root !== undefined) walk(root);
  return plans;
}

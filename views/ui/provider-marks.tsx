// The provider's own mark, drawn monochrome with the current tone. The shapes, viewBoxes,
// fill/stroke groups, transforms and aliases are the legacy `ProviderMark.tsx` ones; an unknown
// provider falls back to the generic Plug glyph instead of an invented brand mark.
import { Canvas, Path2D, token, type CanvasRenderingContext2D } from "nsh";
import { GLYPH_SIZE, Glyph, toneStroke, type ColorToken, type GlyphTone } from "../glyph";

type Paint = "currentColor" | "none";
type LineCap = "butt" | "round" | "square";
type LineJoin = "miter" | "round" | "bevel";

type Attrs = {
  fill?: Paint;
  stroke?: Paint;
  strokeWidth?: number;
  strokeLinecap?: LineCap;
  strokeLinejoin?: LineJoin;
  transform?: string;
};

type Shape =
  | (Attrs & { kind: "path"; d: string })
  | (Attrs & { kind: "rect"; x: number; y: number; width: number; height: number; rx?: number })
  | (Attrs & { kind: "circle"; cx: number; cy: number; r: number });

type Node = Shape | { kind: "group"; attrs?: Attrs; children: Node[] };

type Mark = {
  viewBox: [number, number, number, number];
  nodes: Node[];
};

const path = (d: string, attrs: Attrs = {}): Node => ({ kind: "path", d, ...attrs });
const rect = (x: number, y: number, width: number, height: number, attrs: Attrs & { rx?: number } = {}): Node => ({
  kind: "rect",
  x,
  y,
  width,
  height,
  ...attrs,
});
const circle = (cx: number, cy: number, r: number, attrs: Attrs = {}): Node => ({
  kind: "circle",
  cx,
  cy,
  r,
  ...attrs,
});
const group = (attrs: Attrs, children: Node[]): Node => ({ kind: "group", attrs, children });

/** The exact legacy marks, keyed by the provider id they draw. */
export const PROVIDER_MARKS: Record<string, Mark> = {
  "opencode-go": {
    viewBox: [0, 0, 24, 24],
    nodes: [
      group({ fill: "none", stroke: "currentColor", strokeWidth: 1.8 }, [
        rect(3.5, 3.5, 17, 17),
        rect(8.75, 9, 6.5, 6.5, { fill: "currentColor", stroke: "none" }),
      ]),
    ],
  },
  commandcode: {
    viewBox: [0, 0, 24, 24],
    nodes: [
      path(
        "M8 2.4C5.7 2.45 4.35 2.75 3.45 3.7C2.55 4.65 2.3 6.1 2.25 8.35C2.2 10.15 2.2 13.85 2.25 15.65C2.3 17.9 2.55 19.35 3.45 20.3C4.35 21.25 5.7 21.55 8 21.6C9.9 21.65 14.1 21.65 16 21.6C18.3 21.55 19.65 21.25 20.55 20.3C21.45 19.35 21.7 17.9 21.75 15.65C21.8 13.85 21.8 10.15 21.75 8.35C21.7 6.1 21.45 4.65 20.55 3.7C19.65 2.75 18.3 2.45 16 2.4C14.1 2.35 9.9 2.35 8 2.4Z",
        { fill: "none", stroke: "currentColor", strokeWidth: 1.7, strokeLinejoin: "round" },
      ),
      path(
        "M10 8H14V6.5C14 4.567 15.567 3 17.5 3C19.433 3 21 4.567 21 6.5C21 8.433 19.433 10 17.5 10H16V14H17.5C19.433 14 21 15.567 21 17.5C21 19.433 19.433 21 17.5 21C15.567 21 14 19.433 14 17.5V16H10V17.5C10 19.433 8.433 21 6.5 21C4.567 21 3 19.433 3 17.5C3 15.567 4.567 14 6.5 14H8V10H6.5C4.567 10 3 8.433 3 6.5C3 4.567 4.567 3 6.5 3C8.433 3 10 4.567 10 6.5V8ZM8 8V6.5C8 5.67157 7.32843 5 6.5 5C5.67157 5 5 5.67157 5 6.5C5 7.32843 5.67157 8 6.5 8H8ZM8 16H6.5C5.67157 16 5 16.6716 5 17.5C5 18.3284 5.67157 19 6.5 19C7.32843 19 8 18.3284 8 17.5V16ZM16 8H17.5C18.3284 8 19 7.32843 19 6.5C19 5.67157 18.3284 5 17.5 5C16.6716 5 16 5.67157 16 6.5V8ZM16 16V17.5C16 18.3284 16.6716 19 17.5 19C18.3284 19 19 18.3284 19 17.5C19 16.6716 18.3284 16 17.5 16H16ZM10 10V14H14V10H10Z",
        { fill: "currentColor", transform: "translate(4.56 4.56) scale(.62)" },
      ),
    ],
  },
  cursor: {
    viewBox: [0, 0, 24, 24],
    nodes: [
      group({ transform: "translate(12 12) scale(0.88) translate(-12 -12)" }, [
        path(
          "M22.106 5.68L12.5.135a.998.998 0 00-.998 0L1.893 5.68a.84.84 0 00-.419.726v11.186c0 .3.16.577.42.727l9.607 5.547a.999.999 0 00.998 0l9.608-5.547a.84.84 0 00.42-.727V6.407a.84.84 0 00-.42-.726zm-.603 1.176L12.228 22.92c-.063.108-.228.064-.228-.061V12.34a.59.59 0 00-.295-.51l-9.11-5.26c-.107-.062-.063-.228.062-.228h18.55c.264 0 .428.286.296.514z",
        ),
      ]),
    ],
  },
  anthropic: {
    viewBox: [0, 0, 40, 40],
    nodes: [
      path(
        "M26.9568 9.88184H22.1265L30.7753 31.7848H35.4917L26.9568 9.88184ZM13.028 9.88184L4.4917 31.7848H9.32203L11.2305 27.1793H20.2166L22.0126 31.6724H26.8444L18.0832 9.88184H13.028ZM12.5783 23.1361L15.4987 15.3853L18.5315 23.1361H12.5783Z",
      ),
    ],
  },
  openai: {
    viewBox: [0, 0, 40, 40],
    nodes: [
      path(
        "M32.8377 17.282C33.2127 16.25 33.3072 15.218 33.2127 14.1875C33.1197 13.1571 32.7447 12.1251 32.2752 11.1876C31.4322 9.78209 30.2127 8.6571 28.8072 8.0001C27.3072 7.34461 25.7127 7.15711 24.1197 7.53211C23.3698 6.78212 22.5253 6.12512 21.5878 5.65713C20.6503 5.18913 19.5253 5.00013 18.4948 5.00013C16.8851 4.99074 15.3125 5.48246 13.9948 6.40712C12.6824 7.34311 11.7449 8.6571 11.2754 10.1571C10.1504 10.4376 9.21289 10.9071 8.27539 11.4696C7.4324 12.1251 6.77541 12.9696 6.21291 13.8126C5.36992 15.2195 5.08792 16.8125 5.27542 18.407C5.46399 19.9968 6.11605 21.496 7.1504 22.718C6.79608 23.7086 6.66795 24.7659 6.77541 25.8124C6.86991 26.8444 7.2449 27.8749 7.7129 28.8124C8.55739 30.2194 9.77538 31.3444 11.1824 31.9999C12.6824 32.6569 14.2753 32.8444 15.8698 32.4694C16.6198 33.2194 17.4628 33.8749 18.4003 34.3444C19.3378 34.8139 20.4628 34.9999 21.4948 34.9999C23.1043 35.0097 24.6769 34.5185 25.9947 33.5944C27.3072 32.6569 28.2447 31.3444 28.7127 29.8444C29.7719 29.6432 30.7682 29.1934 31.6197 28.5319C32.4627 27.8749 33.2127 27.1249 33.6822 26.1874C34.5251 24.7819 34.8071 23.1875 34.6196 21.5945C34.4322 20 33.8697 18.5015 32.8377 17.282ZM21.5878 33.0304C20.0878 33.0304 18.9628 32.5609 17.9323 31.7179C17.9323 31.7179 18.0253 31.6234 18.1198 31.6234L24.1197 28.1554C24.2862 28.0803 24.4196 27.9469 24.4947 27.7804C24.5698 27.636 24.6021 27.4731 24.5877 27.3109V18.875L27.1197 20.375V27.3124C27.1455 28.0547 27.0215 28.7945 26.755 29.4878C26.4885 30.181 26.085 30.8134 25.5687 31.3473C25.0523 31.8811 24.4337 32.3054 23.7497 32.5949C23.0658 32.8843 22.3305 33.0314 21.5878 33.0304ZM9.49488 27.8749C8.83789 26.7499 8.55739 25.4374 8.83789 24.125C8.83789 24.125 8.93239 24.2195 9.02539 24.2195L15.0253 27.6874C15.1693 27.7638 15.3325 27.7966 15.4948 27.7819C15.6823 27.7819 15.8698 27.7819 15.9628 27.6874L23.2753 23.4695V26.3749L17.1823 29.9374C16.5506 30.3042 15.8527 30.5427 15.1287 30.6393C14.4046 30.7358 13.6686 30.6884 12.9629 30.4999C11.4629 30.1249 10.2449 29.1874 9.49488 27.8749ZM7.9004 14.8445C8.56239 13.7234 9.58826 12.8627 10.8074 12.4056V19.532C10.8074 19.718 10.8074 19.907 10.9004 20C10.9755 20.1665 11.1089 20.2998 11.2754 20.375L18.5878 24.5944L16.0573 26.0944L10.0574 22.625C9.41842 22.2639 8.85742 21.7797 8.40684 21.2004C7.95627 20.6211 7.62506 19.9582 7.4324 19.25C7.05741 17.8445 7.1504 16.157 7.9004 14.8445ZM28.6197 19.625L21.3073 15.407L23.8377 13.9071L29.8377 17.375C30.7752 17.9375 31.5252 18.6875 31.9947 19.625C32.4642 20.5625 32.7447 21.5945 32.6502 22.7195C32.5603 23.7755 32.1699 24.7837 31.5252 25.6249C30.8697 26.4694 30.0252 27.1249 28.9947 27.4999V20.375C28.9947 20.1875 28.9947 20 28.9002 19.907C28.9002 19.907 28.8072 19.718 28.6197 19.625ZM31.1502 15.875C31.1502 15.875 31.0572 15.782 30.9627 15.782L24.9627 12.3126C24.7752 12.2196 24.6822 12.2196 24.4947 12.2196C24.3072 12.2196 24.1197 12.2196 24.0252 12.3126L16.7128 16.532V13.6251L22.8073 10.0626C23.7448 9.50009 24.7752 9.31259 25.9002 9.31259C26.9322 9.31259 27.9627 9.68759 28.9002 10.3446C29.7447 11.0001 30.4947 11.8446 30.8697 12.7821C31.2447 13.7196 31.3377 14.8445 31.1502 15.875ZM15.4003 21.125L12.8699 19.625V12.5946C12.8699 11.5626 13.1503 10.4376 13.7128 9.59459C14.2753 8.6571 15.1198 8.0001 16.0573 7.53211C17.0127 7.05249 18.0956 6.88812 19.1503 7.06261C20.1823 7.15711 21.2128 7.62511 22.0573 8.2821C22.0573 8.2821 21.9628 8.3751 21.8698 8.3751L15.8698 11.8446C15.7033 11.9197 15.57 12.0531 15.4948 12.2196C15.4003 12.4071 15.4003 12.5001 15.4003 12.6876V21.125ZM16.7128 18.125L19.9948 16.25L23.2753 18.125V21.875L19.9948 23.75L16.7128 21.875V18.125Z",
      ),
    ],
  },
  googlegemini: {
    viewBox: [0, 0, 40, 40],
    nodes: [
      path(
        "M37 20.034C27.8809 20.5837 20.5808 27.8809 20.0326 37H19.966C19.4163 27.8809 12.1177 20.5837 3 20.034V19.9674C12.1191 19.4163 19.4163 12.1191 19.966 3H20.0326C20.5822 12.1191 27.8809 19.4163 37 19.9674V20.034Z",
      ),
    ],
  },
  openrouter: {
    viewBox: [0, 0, 24, 24],
    nodes: [
      path(
        "M16.778 1.844v1.919q-.569-.026-1.138-.032-.708-.008-1.415.037c-1.93.126-4.023.728-6.149 2.237-2.911 2.066-2.731 1.95-4.14 2.75-.396.223-1.342.574-2.185.798-.841.225-1.753.333-1.751.333v4.229s.768.108 1.61.333c.842.224 1.789.575 2.185.799 1.41.798 1.228.683 4.14 2.75 2.126 1.509 4.22 2.11 6.148 2.236.88.058 1.716.041 2.555.005v1.918l7.222-4.168-7.222-4.17v2.176c-.86.038-1.611.065-2.278.021-1.364-.09-2.417-.357-3.979-1.465-2.244-1.593-2.866-2.027-3.68-2.508.889-.518 1.449-.906 3.822-2.59 1.56-1.109 2.614-1.377 3.978-1.466.667-.044 1.418-.017 2.278.02v2.176L24 6.014Z",
      ),
    ],
  },
  deepseek: {
    viewBox: [0, 0, 24, 24],
    nodes: [
      path(
        "M23.748 4.651c-.254-.124-.364.113-.512.233-.051.04-.094.09-.137.137-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.155-.708-.311-.955-.65-.172-.24-.219-.509-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.094.172.187.129.323-.082.28-.18.553-.266.833-.055.179-.137.218-.328.14a5.5 5.5 0 0 1-1.737-1.179c-.857-.828-1.631-1.743-2.597-2.46a12 12 0 0 0-.689-.47c-.985-.957.13-1.743.387-1.836.27-.098.094-.433-.778-.428-.872.003-1.67.295-2.687.685a3 3 0 0 1-.465.136 9.6 9.6 0 0 0-2.883-.101c-1.885.21-3.39 1.1-4.497 2.622C.082 8.776-.231 10.854.152 13.02c.403 2.284 1.568 4.175 3.36 5.653 1.857 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.132-.284 4.994-1.86.47.234.962.328 1.78.398.629.058 1.235-.031 1.705-.129.735-.155.684-.836.418-.961-2.155-1.004-1.682-.595-2.112-.926 1.095-1.295 2.768-3.598 3.284-6.733.05-.346.115-.834.108-1.114-.004-.171.035-.238.23-.257a4.2 4.2 0 0 0 1.545-.475c1.397-.763 1.96-2.016 2.093-3.517.02-.23-.004-.467-.247-.588M11.58 18.168c-2.088-1.642-3.101-2.183-3.52-2.16-.39.024-.32.472-.234.763.09.288.207.487.371.74.114.167.192.416-.113.603-.673.416-1.842-.14-1.897-.168-1.361-.801-2.5-1.86-3.301-3.306-.775-1.393-1.225-2.888-1.299-4.482-.02-.385.094-.522.477-.592a4.7 4.7 0 0 1 1.53-.038c2.131.311 3.946 1.264 5.467 2.774.868.86 1.525 1.887 2.202 2.89.72 1.066 1.494 2.082 2.48 2.915.348.291.626.513.892.677-.802.09-2.14.109-3.055-.615zm1.001-6.44a.306.306 0 0 1 .415-.287.3.3 0 0 1 .113.074.3.3 0 0 1 .086.214c0 .17-.136.307-.308.307a.303.303 0 0 1-.306-.307m3.11 1.596c-.2.081-.4.151-.591.16a1.25 1.25 0 0 1-.798-.254c-.274-.23-.47-.358-.551-.758a1.7 1.7 0 0 1 .015-.588c.07-.327-.007-.537-.238-.727-.188-.156-.426-.199-.689-.199a.6.6 0 0 1-.254-.078.253.253 0 0 1-.114-.358 1 1 0 0 1 .192-.21c.356-.202.767-.136 1.146.016.352.144.618.408 1.001.782.392.451.462.576.685.915.176.264.336.536.446.848.066.194-.02.353-.25.45",
      ),
    ],
  },
  hopper: {
    viewBox: [0, 0, 32, 32],
    nodes: [
      group({ fill: "none", stroke: "currentColor", strokeWidth: 2 }, [
        rect(2, 2, 28, 28, { rx: 5 }),
        path("M12 2v28M20 2v28M2 12h28M2 20h28"),
      ]),
    ],
  },
  local: {
    viewBox: [0, 0, 32, 32],
    nodes: [
      group({ fill: "none", stroke: "currentColor", strokeWidth: 2, strokeLinecap: "round" }, [
        rect(7, 7, 18, 18, { rx: 4 }),
        rect(12, 12, 8, 8, { rx: 1.5 }),
        path("M12 2v5M20 2v5M12 25v5M20 25v5M2 12h5M2 20h5M25 12h5M25 20h5"),
      ]),
    ],
  },
  silkcompute: {
    viewBox: [0, 0, 1038, 681],
    nodes: [
      path(
        "M0 273.63C0 269.39 1.69 265.31 4.69 262.31L35.31 231.69C38.31 228.69 42.39 227 46.63 227L191 227C210.88 227 227 210.88 227 191L227 46.63C227 42.39 228.69 38.31 231.69 35.31L262.31 4.69C265.31 1.69 269.39 0 273.63 0L407.37 0C411.61 0 415.69 1.69 418.69 4.69L449.31 35.31C452.31 38.31 454 42.39 454 46.63L454 191C454 210.88 470.12 227 490 227L634.37 227C638.61 227 642.69 228.69 645.69 231.69L676.31 262.31C679.31 265.31 681 269.39 681 273.63L681 418C681 437.88 697.12 454 717 454L718 454C737.88 454 754 437.88 754 418L754 46.63C754 42.39 755.69 38.31 758.69 35.31L789.31 4.69C792.31 1.69 796.39 0 800.63 0L991.37 0C995.61 0 999.69 1.69 1002.69 4.69L1033.31 35.31C1036.31 38.31 1038 42.39 1038 46.63L1038 107.37C1038 111.61 1036.31 115.69 1033.31 118.69L1002.69 149.31C999.69 152.31 995.61 154 991.37 154L944 154C924.12 154 908 170.12 908 190L908 567.5C908 630.19 857.19 681 794.5 681L46.63 681C42.39 681 38.31 679.31 35.31 676.31L4.69 645.69C1.69 642.69 0 638.61 0 634.37ZM227 263C227 243.12 243.12 227 263 227L418 227C437.88 227 454 243.12 454 263L454 418C454 437.88 437.88 454 418 454L263 454C243.12 454 227 437.88 227 418Z",
      ),
    ],
  },
  freellmapi: {
    viewBox: [0, 0, 32, 32],
    nodes: [
      group(
        { fill: "none", stroke: "currentColor", strokeWidth: 2.2, strokeLinecap: "round", strokeLinejoin: "round" },
        [path("M5 8h22M5 16h14M5 24h22"), path("M19 13l4 3-4 3")],
      ),
    ],
  },
  "9router": {
    viewBox: [0, 0, 32, 32],
    nodes: [
      group({ fill: "currentColor" }, [
        circle(6, 6, 2.2),
        circle(16, 6, 2.2),
        circle(26, 6, 2.2),
        circle(6, 16, 2.2),
        circle(16, 16, 2.2),
        circle(26, 16, 2.2),
        circle(6, 26, 2.2),
        circle(16, 26, 2.2),
        circle(26, 26, 2.2),
      ]),
    ],
  },
  omniroute: {
    viewBox: [0, 0, 32, 32],
    nodes: [
      group({ fill: "none", stroke: "currentColor", strokeWidth: 2.2, strokeLinecap: "round" }, [
        circle(16, 16, 4.5),
        path("M16 11.5V4M20.5 16H28M16 20.5V28M11.5 16H4"),
      ]),
    ],
  },
};

/** Legacy aliases: an alternate provider id that draws another provider's mark. */
export const PROVIDER_ALIASES: Record<string, string> = {
  claude: "anthropic",
  codex: "openai",
  chatgpt: "openai",
  antigravity: "googlegemini",
  agy: "googlegemini",
  google: "googlegemini",
  gemini: "googlegemini",
  opencode: "opencode-go",
  "command-code": "commandcode",
  "cursor-agent": "cursor",
};

const hasMark = (key: string): boolean => Object.prototype.hasOwnProperty.call(PROVIDER_MARKS, key);

/** The mark key for a provider id or legacy alias, or `null` when no legacy mark exists. */
export function providerMarkKey(provider: string): string | null {
  const key = String(provider ?? "").toLowerCase();
  if (hasMark(key)) return key;
  const alias = PROVIDER_ALIASES[key];
  return alias !== undefined && hasMark(alias) ? alias : null;
}

type DrawState = {
  fill: Paint;
  stroke: Paint;
  strokeWidth: number;
  lineCap: LineCap;
  lineJoin: LineJoin;
};

const DEFAULT_STATE: DrawState = {
  fill: "currentColor",
  stroke: "none",
  strokeWidth: 1,
  lineCap: "butt",
  lineJoin: "miter",
};

function applyTransform(cx: CanvasRenderingContext2D, transform: string | undefined): void {
  if (transform === undefined || transform === "") return;
  const pattern = /(translate|scale|rotate)\s*\(([^)]*)\)/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(transform)) !== null) {
    const kind = match[1];
    const values = (match[2] ?? "")
      .trim()
      .split(/[\s,]+/)
      .filter((part) => part !== "")
      .map((part) => Number(part))
      .filter((value) => Number.isFinite(value));
    if (kind === "translate") {
      cx.translate(values[0] ?? 0, values[1] ?? 0);
    } else if (kind === "scale") {
      cx.scale(values[0] ?? 1, values[1] ?? values[0] ?? 1);
    } else if (kind === "rotate") {
      const degrees = values[0] ?? 0;
      const radians = (degrees * Math.PI) / 180;
      if (values.length >= 3) {
        const aboutX = values[1] ?? 0;
        const aboutY = values[2] ?? 0;
        cx.translate(aboutX, aboutY);
        cx.rotate(radians);
        cx.translate(-aboutX, -aboutY);
      } else {
        cx.rotate(radians);
      }
    }
  }
}

function shapePath(shape: Shape): Path2D {
  if (shape.kind === "path") return new Path2D(shape.d);
  const built = new Path2D();
  if (shape.kind === "rect") {
    if (shape.rx !== undefined && shape.rx > 0) {
      built.roundRect(shape.x, shape.y, shape.width, shape.height, shape.rx);
    } else {
      built.rect(shape.x, shape.y, shape.width, shape.height);
    }
    return built;
  }
  built.moveTo(shape.cx + shape.r, shape.cy);
  built.arc(shape.cx, shape.cy, shape.r, 0, Math.PI * 2);
  built.closePath();
  return built;
}

function paintNode(cx: CanvasRenderingContext2D, node: Node, inherited: DrawState, color: string): void {
  if (node.kind === "group") {
    const attrs = node.attrs;
    const next: DrawState = {
      fill: attrs?.fill ?? inherited.fill,
      stroke: attrs?.stroke ?? inherited.stroke,
      strokeWidth: attrs?.strokeWidth ?? inherited.strokeWidth,
      lineCap: attrs?.strokeLinecap ?? inherited.lineCap,
      lineJoin: attrs?.strokeLinejoin ?? inherited.lineJoin,
    };
    const transformed = attrs?.transform !== undefined;
    if (transformed) {
      cx.save();
      applyTransform(cx, attrs.transform);
    }
    for (const child of node.children) paintNode(cx, child, next, color);
    if (transformed) cx.restore();
    return;
  }
  const state: DrawState = {
    fill: node.fill ?? inherited.fill,
    stroke: node.stroke ?? inherited.stroke,
    strokeWidth: node.strokeWidth ?? inherited.strokeWidth,
    lineCap: node.strokeLinecap ?? inherited.lineCap,
    lineJoin: node.strokeLinejoin ?? inherited.lineJoin,
  };
  const path = shapePath(node);
  cx.save();
  applyTransform(cx, node.transform);
  if (state.fill === "currentColor") {
    cx.fillStyle = color;
    cx.fill(path, "nonzero");
  }
  if (state.stroke === "currentColor") {
    cx.strokeStyle = color;
    cx.lineWidth = state.strokeWidth;
    cx.lineCap = state.lineCap;
    cx.lineJoin = state.lineJoin;
    cx.stroke(path);
  }
  cx.restore();
}

function markColor(tone: GlyphTone | undefined, color: ColorToken | undefined, tint: string | undefined): string {
  if (tint !== undefined) return tint;
  if (tone !== undefined) return toneStroke(tone);
  return token(color ?? "muted-foreground");
}

/** The legacy provider mark, mono in the current tone, scaled from its own viewBox. */
export function ProviderMark(props: {
  provider: string;
  size?: number;
  tone?: GlyphTone;
  color?: ColorToken;
  tint?: string;
}) {
  const size = (): number => props.size ?? GLYPH_SIZE.badge;
  const key = (): string | null => providerMarkKey(props.provider);
  return (
    <If
      when={key() === null}
      else={
        <Canvas
          accessibilityElementsHidden
          class="shrink-0"
          testID={`provider-mark ${key() ?? ""}`}
          style={{ width: size(), height: size() }}
          draw={(cx) => {
            const resolved = key();
            if (resolved === null) return;
            const mark = PROVIDER_MARKS[resolved]!;
            const box = size();
            const [minX, minY, width, height] = mark.viewBox;
            const scale = Math.min(box / width, box / height);
            const offsetX = (box - width * scale) / 2;
            const offsetY = (box - height * scale) / 2;
            const color = markColor(props.tone, props.color, props.tint);
            cx.save();
            cx.translate(offsetX, offsetY);
            cx.scale(scale, scale);
            cx.translate(-minX, -minY);
            for (const node of mark.nodes) paintNode(cx, node, DEFAULT_STATE, color);
            cx.restore();
          }}
        />
      }
    >
      <Glyph
        name="Plug"
        size={size()}
        {...(props.tint !== undefined
          ? { tint: props.tint }
          : props.tone !== undefined || props.color === undefined
            ? { tone: props.tone ?? "neutral" }
            : { color: props.color })}
      />
    </If>
  );
}

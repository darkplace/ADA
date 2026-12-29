import { Canvas, Text, View, cleanup, effect, host, signal, token, untracked, type CanvasRenderingContext2D, type CanvasSize } from "nsh";
import { Button } from "nsh/base";
import { fmtBytes, fmtInt } from "./format";
import { failureFor, openPath } from "./fsopen";
import { Glyph, GlyphTile } from "./glyph";
import { library } from "./library";
import { t } from "./store";
import type { Asset } from "./types";
import { ActionButton, ActionToolbar, ActionToolbarGroup, ActionToolbarSeparator, DISABLED, FOCUS, HintBox, IconButton, Tip, fullTip, round } from "./ui/kit";
import { Badge, ErrorBanner, SummaryLine } from "./ui/surfaces";

export interface ModelStats {
  vertices: number;
  triangles: number;
  meshes: number;
  animations: number;
}

interface RenderTriangle {
  x0: number;
  y0: number;
  z0: number;
  x1: number;
  y1: number;
  z1: number;
  x2: number;
  y2: number;
  z2: number;
  nx: number;
  ny: number;
  nz: number;
  r: number;
  g: number;
  b: number;
}

interface ParsedMesh {
  stats: ModelStats;
  triangles: RenderTriangle[];
}

interface ProjectedTriangle {
  sx0: number;
  sy0: number;
  sx1: number;
  sy1: number;
  sx2: number;
  sy2: number;
  avgZ: number;
  nx: number;
  ny: number;
  nz: number;
  r: number;
  g: number;
  b: number;
}

const GLB_MAGIC = 0x46546c67;
const CHUNK_JSON = 0x4e4f534a;
const CHUNK_BIN = 0x004e4942;
const MAX_GLB_BYTES = 16 * 1024 * 1024;
const MAX_RENDER_TRIANGLES = 2500;
const TWO_PI = Math.PI * 2;
const DEFAULT_YAW = 0.6;
const DEFAULT_PITCH = 0.35;
const DEFAULT_ZOOM = 1.0;

let sequence = 0;

/** Protocol state separate from rendering: never confuses received bytes with a drawn GLB. */
export function viewerSession(
  id: string,
  which: "model" | "file" | { projectId: string; assetId: string },
  send: (data: string) => void,
  onStats?: (stats: ModelStats) => void,
) {
  const status = signal<"loading" | "ready" | "error">("loading");
  const error = signal("");
  const stats = signal<ModelStats | null>(null);
  const requestId = `model-viewer-${++sequence}`;
  let booted = false;
  let bytes: string | null = null;
  let sent = false;
  let disposed = false;

  const fail = (reason: string) => {
    if (!disposed) {
      error.set(reason);
      status.set("error");
    }
  };
  const flush = () => {
    if (disposed || !booted || bytes === null || sent || status() === "error") return;
    sent = true;
    try {
      send(JSON.stringify({ type: "model", base64: bytes }));
      bytes = null;
    } catch (e) {
      sent = false;
      fail(String(e));
    }
  };

  const stop =
    typeof which === "string"
      ? host.on<{ requestId: string; id: string; base64?: string; error?: string }>("ada.examples.bytes", (reply) => {
          if (disposed || reply.requestId !== requestId || reply.id !== id) return;
          if (typeof reply.error === "string") fail(reply.error);
          else if (typeof reply.base64 === "string") {
            bytes = reply.base64;
            flush();
          } else fail("Invalid ada.examples.bytes response");
        })
      : host.on<{ projectId?: unknown; assetId?: unknown; base64?: unknown; error?: unknown }>("media.bytes", (reply) => {
          if (disposed || reply?.projectId !== which.projectId || reply?.assetId !== which.assetId) return;
          if (typeof reply.error === "string" && reply.error !== "") fail(reply.error);
          else if (typeof reply.base64 === "string" && reply.base64 !== "") {
            bytes = reply.base64;
            flush();
          } else fail("Invalid media.bytes response");
        });

  const timer = setTimeout(() => fail(t("main.error.mediaTimeout")), 30000);
  try {
    if (typeof which === "string") {
      host.post("ada.examples.bytes", { requestId, id, which });
    } else {
      host.post("media.bytes", { projectId: which.projectId, assetId: which.assetId });
    }
  } catch (e) {
    fail(String(e));
  }

  return {
    status,
    error,
    stats,
    fail,
    message(data: string) {
      if (disposed || status() === "error") return;
      try {
        const message = JSON.parse(data) as { type?: unknown; error?: unknown; stats?: ModelStats };
        if (message.type === "boot") {
          booted = true;
          flush();
        }
        if (message.type === "ready" && sent) {
          clearTimeout(timer);
          if (message.stats) {
            stats.set(message.stats);
            onStats?.(message.stats);
          }
          status.set("ready");
        }
        if (message.type === "error") fail(String(message.error));
      } catch (e) {
        fail(String(e));
      }
    },
    dispose() {
      disposed = true;
      bytes = null;
      clearTimeout(timer);
      stop();
    },
  };
}

// ---- Base64 & GLB v2 Decoder -------------------------------------------------------------------

const B64_LOOKUP = (() => {
  const table = new Int16Array(256).fill(-1);
  const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  for (let i = 0; i < chars.length; i++) table[chars.charCodeAt(i)] = i;
  return table;
})();

function base64ToBytes(input: string): Uint8Array {
  const clean = input.replace(/\s+/g, "");
  const len = clean.length;
  if (len === 0) return new Uint8Array(0);
  if (len % 4 !== 0) throw new Error(t("model.unreadable"));
  let padding = 0;
  if (clean.endsWith("==")) padding = 2;
  else if (clean.endsWith("=")) padding = 1;
  const outLen = (len >> 2) * 3 - padding;
  const out = new Uint8Array(outLen);
  let outIdx = 0;
  for (let i = 0; i < len; i += 4) {
    const c0 = B64_LOOKUP[clean.charCodeAt(i)] ?? -1;
    const c1 = B64_LOOKUP[clean.charCodeAt(i + 1)] ?? -1;
    const c2 = clean.charCodeAt(i + 2) === 61 ? 0 : (B64_LOOKUP[clean.charCodeAt(i + 2)] ?? -1);
    const c3 = clean.charCodeAt(i + 3) === 61 ? 0 : (B64_LOOKUP[clean.charCodeAt(i + 3)] ?? -1);
    if (c0 < 0 || c1 < 0 || c2 < 0 || c3 < 0) throw new Error(t("model.unreadable"));
    const triple = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
    if (outIdx < outLen) out[outIdx++] = (triple >> 16) & 0xff;
    if (outIdx < outLen) out[outIdx++] = (triple >> 8) & 0xff;
    if (outIdx < outLen) out[outIdx++] = triple & 0xff;
  }
  return out;
}

function decodeUtf8(bytes: Uint8Array, start: number, end: number): string {
  const slice = bytes.subarray(start, end);
  if (typeof TextDecoder === "function") {
    return new TextDecoder("utf-8").decode(slice);
  }
  let out = "";
  let i = 0;
  while (i < slice.length) {
    const b0 = slice[i++]!;
    if (b0 < 0x80) out += String.fromCharCode(b0);
    else if (b0 < 0xe0) out += String.fromCharCode(((b0 & 0x1f) << 6) | ((slice[i++] ?? 0) & 0x3f));
    else if (b0 < 0xf0) out += String.fromCharCode(((b0 & 0x0f) << 12) | (((slice[i++] ?? 0) & 0x3f) << 6) | ((slice[i++] ?? 0) & 0x3f));
    else {
      const cp = ((b0 & 0x07) << 18) | (((slice[i++] ?? 0) & 0x3f) << 12) | (((slice[i++] ?? 0) & 0x3f) << 6) | ((slice[i++] ?? 0) & 0x3f);
      const adj = cp - 0x10000;
      out += String.fromCharCode(0xd800 + (adj >> 10), 0xdc00 + (adj & 0x3ff));
    }
  }
  return out;
}

type Mat4 = Float64Array;

function mat4Identity(): Mat4 {
  const m = new Float64Array(16);
  m[0] = m[5] = m[10] = m[15] = 1;
  return m;
}

function mat4Multiply(a: Mat4, b: Mat4): Mat4 {
  const out = new Float64Array(16);
  for (let c = 0; c < 4; c++) {
    for (let r = 0; r < 4; r++) {
      out[c * 4 + r] =
        a[r]! * b[c * 4]! +
        a[4 + r]! * b[c * 4 + 1]! +
        a[8 + r]! * b[c * 4 + 2]! +
        a[12 + r]! * b[c * 4 + 3]!;
    }
  }
  return out;
}

interface GltfNode {
  mesh?: number;
  children?: number[];
  matrix?: number[];
  translation?: number[];
  rotation?: number[];
  scale?: number[];
}

function mat4FromNode(node: GltfNode): Mat4 {
  if (Array.isArray(node.matrix) && node.matrix.length === 16) {
    return Float64Array.from(node.matrix);
  }
  const tVec = Array.isArray(node.translation) && node.translation.length === 3 ? node.translation : [0, 0, 0];
  const rVec = Array.isArray(node.rotation) && node.rotation.length === 4 ? node.rotation : [0, 0, 0, 1];
  const sVec = Array.isArray(node.scale) && node.scale.length === 3 ? node.scale : [1, 1, 1];
  const [qx, qy, qz, qw] = rVec as [number, number, number, number];
  const [sx, sy, sz] = sVec as [number, number, number];
  const x2 = qx + qx, y2 = qy + qy, z2 = qz + qz;
  const xx = qx * x2, xy = qx * y2, xz = qx * z2;
  const yy = qy * y2, yz = qy * z2, zz = qz * z2;
  const wx = qw * x2, wy = qw * y2, wz = qw * z2;
  const m = new Float64Array(16);
  m[0] = (1 - (yy + zz)) * sx;
  m[1] = (xy + wz) * sx;
  m[2] = (xz - wy) * sx;
  m[4] = (xy - wz) * sy;
  m[5] = (1 - (xx + zz)) * sy;
  m[6] = (yz + wx) * sy;
  m[8] = (xz + wy) * sz;
  m[9] = (yz - wx) * sz;
  m[10] = (1 - (xx + yy)) * sz;
  m[12] = tVec[0]!;
  m[13] = tVec[1]!;
  m[14] = tVec[2]!;
  m[15] = 1;
  return m;
}

interface GltfAccessor {
  bufferView?: number;
  byteOffset?: number;
  componentType: number;
  count: number;
  type: string;
}

interface GltfBufferView {
  buffer?: number;
  byteOffset?: number;
  byteLength: number;
  byteStride?: number;
}

interface GltfPrimitive {
  attributes?: Record<string, number>;
  indices?: number;
  material?: number;
  mode?: number;
}

interface GltfDocument {
  scene?: number;
  scenes?: { nodes?: number[] }[];
  nodes?: GltfNode[];
  meshes?: { primitives?: GltfPrimitive[] }[];
  animations?: unknown[];
  accessors?: GltfAccessor[];
  bufferViews?: GltfBufferView[];
  materials?: { pbrMetallicRoughness?: { baseColorFactor?: number[] } }[];
}

interface PrimitiveSource {
  posStart: number;
  posStride: number;
  posCount: number;
  normStart: number | null;
  normStride: number;
  idxStart: number | null;
  idxCompType: number;
  triCount: number;
  matrix: Mat4;
  color: [number, number, number];
}

function readIndex(dv: DataView, start: number, compType: number, index: number): number {
  if (compType === 5123) return dv.getUint16(start + index * 2, true);
  if (compType === 5125) return dv.getUint32(start + index * 4, true);
  if (compType === 5121) return dv.getUint8(start + index);
  return index;
}

function parseGlb(base64: string): ParsedMesh {
  const bytes = base64ToBytes(base64);
  if (bytes.byteLength < 12) throw new Error("Invalid GLB header");
  const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const magic = dv.getUint32(0, true);
  const version = dv.getUint32(4, true);
  const totalLength = dv.getUint32(8, true);
  if (magic !== GLB_MAGIC || version !== 2 || totalLength < 12 || totalLength > bytes.byteLength) {
    throw new Error("Invalid GLB header");
  }

  let jsonText = "";
  let binOffset = 0;
  let binLength = 0;
  let offset = 12;
  while (offset + 8 <= totalLength) {
    const chunkLen = dv.getUint32(offset, true);
    const chunkType = dv.getUint32(offset + 4, true);
    const start = offset + 8;
    const end = start + chunkLen;
    if (end > totalLength) break;
    if (chunkType === CHUNK_JSON) jsonText = decodeUtf8(bytes, start, end);
    else if (chunkType === CHUNK_BIN && binLength === 0) {
      binOffset = start;
      binLength = chunkLen;
    }
    offset = end;
  }

  if (jsonText === "") throw new Error("Missing GLB JSON chunk");
  const gltf = JSON.parse(jsonText) as GltfDocument;
  const meshes = Array.isArray(gltf.meshes) ? gltf.meshes : [];
  const animations = Array.isArray(gltf.animations) ? gltf.animations : [];
  const accessors = Array.isArray(gltf.accessors) ? gltf.accessors : [];
  const bufferViews = Array.isArray(gltf.bufferViews) ? gltf.bufferViews : [];
  const materials = Array.isArray(gltf.materials) ? gltf.materials : [];
  const nodes = Array.isArray(gltf.nodes) ? gltf.nodes : [];

  const instances: { meshIdx: number; matrix: Mat4 }[] = [];
  if (nodes.length > 0) {
    const isChild = new Set<number>();
    for (const n of nodes) {
      if (Array.isArray(n.children)) for (const c of n.children) isChild.add(c);
    }
    const sceneIdx = typeof gltf.scene === "number" ? gltf.scene : 0;
    const rootNodes =
      gltf.scenes?.[sceneIdx]?.nodes ??
      nodes.map((_, idx) => idx).filter((idx) => !isChild.has(idx));
    const walk = (nodeIdx: number, parentMat: Mat4, depth: number) => {
      if (depth > 64) return;
      const node = nodes[nodeIdx];
      if (!node) return;
      const world = mat4Multiply(parentMat, mat4FromNode(node));
      if (typeof node.mesh === "number" && node.mesh >= 0 && node.mesh < meshes.length) {
        instances.push({ meshIdx: node.mesh, matrix: world });
      }
      if (Array.isArray(node.children)) {
        for (const childIdx of node.children) walk(childIdx, world, depth + 1);
      }
    };
    const ident = mat4Identity();
    for (const rootIdx of rootNodes) walk(rootIdx, ident, 0);
  }
  if (instances.length === 0) {
    const ident = mat4Identity();
    for (let i = 0; i < meshes.length; i++) instances.push({ meshIdx: i, matrix: ident });
  }

  const sources: PrimitiveSource[] = [];
  let totalVertices = 0;
  let totalTriangles = 0;

  for (const inst of instances) {
    const mesh = meshes[inst.meshIdx];
    if (!mesh || !Array.isArray(mesh.primitives)) continue;
    for (const prim of mesh.primitives) {
      if (prim.mode !== undefined && prim.mode !== 4) continue;
      const posIdx = prim.attributes?.POSITION;
      if (typeof posIdx !== "number") continue;
      const posAcc = accessors[posIdx];
      if (!posAcc || posAcc.componentType !== 5126 || posAcc.type !== "VEC3" || typeof posAcc.bufferView !== "number") continue;
      const posView = bufferViews[posAcc.bufferView];
      if (!posView) continue;
      const posStart = binOffset + (posView.byteOffset ?? 0) + (posAcc.byteOffset ?? 0);
      const posStride = posView.byteStride ?? 12;
      if (posStart + (posAcc.count > 0 ? (posAcc.count - 1) * posStride + 12 : 0) > binOffset + binLength) continue;

      let normStart: number | null = null;
      let normStride = 12;
      const normIdx = prim.attributes?.NORMAL;
      if (typeof normIdx === "number") {
        const normAcc = accessors[normIdx];
        if (normAcc && normAcc.componentType === 5126 && normAcc.type === "VEC3" && typeof normAcc.bufferView === "number") {
          const normView = bufferViews[normAcc.bufferView];
          if (normView) {
            const ns = binOffset + (normView.byteOffset ?? 0) + (normAcc.byteOffset ?? 0);
            const nst = normView.byteStride ?? 12;
            if (ns + (normAcc.count > 0 ? (normAcc.count - 1) * nst + 12 : 0) <= binOffset + binLength) {
              normStart = ns;
              normStride = nst;
            }
          }
        }
      }

      let idxStart: number | null = null;
      let idxCompType = 0;
      let triCount = Math.floor(posAcc.count / 3);
      if (typeof prim.indices === "number") {
        const idxAcc = accessors[prim.indices];
        if (idxAcc && typeof idxAcc.bufferView === "number") {
          const idxView = bufferViews[idxAcc.bufferView];
          const compSize = idxAcc.componentType === 5125 ? 4 : idxAcc.componentType === 5123 ? 2 : idxAcc.componentType === 5121 ? 1 : 0;
          if (idxView && compSize > 0) {
            const is = binOffset + (idxView.byteOffset ?? 0) + (idxAcc.byteOffset ?? 0);
            if (is + idxAcc.count * compSize <= binOffset + binLength) {
              idxStart = is;
              idxCompType = idxAcc.componentType;
              triCount = Math.floor(idxAcc.count / 3);
            }
          }
        }
      }

      if (triCount <= 0) continue;
      const baseColor = typeof prim.material === "number" ? materials[prim.material]?.pbrMetallicRoughness?.baseColorFactor : undefined;
      const color: [number, number, number] =
        Array.isArray(baseColor) &&
        baseColor.length >= 3 &&
        Number.isFinite(baseColor[0]) &&
        Number.isFinite(baseColor[1]) &&
        Number.isFinite(baseColor[2])
          ? [clamp01(baseColor[0]!), clamp01(baseColor[1]!), clamp01(baseColor[2]!)]
          : [0.62, 0.74, 0.88];

      totalVertices += posAcc.count;
      totalTriangles += triCount;
      sources.push({
        posStart,
        posStride,
        posCount: posAcc.count,
        normStart,
        normStride,
        idxStart,
        idxCompType,
        triCount,
        matrix: inst.matrix,
        color,
      });
    }
  }

  const stats: ModelStats = {
    vertices: totalVertices,
    triangles: totalTriangles,
    meshes: meshes.length,
    animations: animations.length,
  };

  if (totalTriangles === 0) throw new Error(t("model.unreadable"));

  const stride = totalTriangles > MAX_RENDER_TRIANGLES ? totalTriangles / MAX_RENDER_TRIANGLES : 1;
  const triangles: RenderTriangle[] = [];
  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;

  const transformPos = (m: Mat4, x: number, y: number, z: number): [number, number, number] => [
    m[0]! * x + m[4]! * y + m[8]! * z + m[12]!,
    m[1]! * x + m[5]! * y + m[9]! * z + m[13]!,
    m[2]! * x + m[6]! * y + m[10]! * z + m[14]!,
  ];
  const transformDir = (m: Mat4, x: number, y: number, z: number): [number, number, number] => [
    m[0]! * x + m[4]! * y + m[8]! * z,
    m[1]! * x + m[5]! * y + m[9]! * z,
    m[2]! * x + m[6]! * y + m[10]! * z,
  ];

  let cursor = 0;
  let nextSample = 0;
  for (const src of sources) {
    const endCursor = cursor + src.triCount;
    while (nextSample < endCursor && triangles.length < MAX_RENDER_TRIANGLES) {
      const localTri = Math.min(src.triCount - 1, Math.floor(nextSample - cursor));
      const base = localTri * 3;
      const i0 = src.idxStart !== null ? readIndex(dv, src.idxStart, src.idxCompType, base) : base;
      const i1 = src.idxStart !== null ? readIndex(dv, src.idxStart, src.idxCompType, base + 1) : base + 1;
      const i2 = src.idxStart !== null ? readIndex(dv, src.idxStart, src.idxCompType, base + 2) : base + 2;

      if (i0 < src.posCount && i1 < src.posCount && i2 < src.posCount) {
        const o0 = src.posStart + i0 * src.posStride;
        const o1 = src.posStart + i1 * src.posStride;
        const o2 = src.posStart + i2 * src.posStride;
        const [x0, y0, z0] = transformPos(src.matrix, dv.getFloat32(o0, true), dv.getFloat32(o0 + 4, true), dv.getFloat32(o0 + 8, true));
        const [x1, y1, z1] = transformPos(src.matrix, dv.getFloat32(o1, true), dv.getFloat32(o1 + 4, true), dv.getFloat32(o1 + 8, true));
        const [x2, y2, z2] = transformPos(src.matrix, dv.getFloat32(o2, true), dv.getFloat32(o2 + 4, true), dv.getFloat32(o2 + 8, true));

        if (x0 < minX) minX = x0; if (x0 > maxX) maxX = x0;
        if (x1 < minX) minX = x1; if (x1 > maxX) maxX = x1;
        if (x2 < minX) minX = x2; if (x2 > maxX) maxX = x2;
        if (y0 < minY) minY = y0; if (y0 > maxY) maxY = y0;
        if (y1 < minY) minY = y1; if (y1 > maxY) maxY = y1;
        if (y2 < minY) minY = y2; if (y2 > maxY) maxY = y2;
        if (z0 < minZ) minZ = z0; if (z0 > maxZ) maxZ = z0;
        if (z1 < minZ) minZ = z1; if (z1 > maxZ) maxZ = z1;
        if (z2 < minZ) minZ = z2; if (z2 > maxZ) maxZ = z2;

        let nx = 0, ny = 1, nz = 0;
        if (src.normStart !== null) {
          const no0 = src.normStart + i0 * src.normStride;
          const no1 = src.normStart + i1 * src.normStride;
          const no2 = src.normStart + i2 * src.normStride;
          const [nx0, ny0, nz0] = transformDir(src.matrix, dv.getFloat32(no0, true), dv.getFloat32(no0 + 4, true), dv.getFloat32(no0 + 8, true));
          const [nx1, ny1, nz1] = transformDir(src.matrix, dv.getFloat32(no1, true), dv.getFloat32(no1 + 4, true), dv.getFloat32(no1 + 8, true));
          const [nx2, ny2, nz2] = transformDir(src.matrix, dv.getFloat32(no2, true), dv.getFloat32(no2 + 4, true), dv.getFloat32(no2 + 8, true));
          nx = nx0 + nx1 + nx2;
          ny = ny0 + ny1 + ny2;
          nz = nz0 + nz1 + nz2;
        } else {
          const ux = x1 - x0, uy = y1 - y0, uz = z1 - z0;
          const vx = x2 - x0, vy = y2 - y0, vz = z2 - z0;
          nx = uy * vz - uz * vy;
          ny = uz * vx - ux * vz;
          nz = ux * vy - uy * vx;
        }
        const nLen = Math.hypot(nx, ny, nz);
        if (nLen > 1e-6) {
          nx /= nLen;
          ny /= nLen;
          nz /= nLen;
        } else {
          nx = 0;
          ny = 1;
          nz = 0;
        }
        triangles.push({
          x0, y0, z0, x1, y1, z1, x2, y2, z2,
          nx, ny, nz,
          r: src.color[0], g: src.color[1], b: src.color[2],
        });
      }
      nextSample += stride;
    }
    cursor = endCursor;
  }

  const cx = (minX + maxX) * 0.5;
  const cy = (minY + maxY) * 0.5;
  const cz = (minZ + maxZ) * 0.5;
  const halfExtent = Math.max(1e-5, (maxX - minX) * 0.5, (maxY - minY) * 0.5, (maxZ - minZ) * 0.5);
  const normScale = 1.0 / halfExtent;
  for (const tri of triangles) {
    tri.x0 = (tri.x0 - cx) * normScale;
    tri.y0 = (tri.y0 - cy) * normScale;
    tri.z0 = (tri.z0 - cz) * normScale;
    tri.x1 = (tri.x1 - cx) * normScale;
    tri.y1 = (tri.y1 - cy) * normScale;
    tri.z1 = (tri.z1 - cz) * normScale;
    tri.x2 = (tri.x2 - cx) * normScale;
    tri.y2 = (tri.y2 - cy) * normScale;
    tri.z2 = (tri.z2 - cz) * normScale;
  }

  return { stats, triangles };
}

function clamp01(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.min(1, Math.max(0, v));
}

const HEX_CHAR_CODES = [48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 97, 98, 99, 100, 101, 102] as const;

/** Builds a flat `#rrggbb` string via `String.fromCharCode` (never a QuickJS rope string, which `nsh-js` 0.9.0 drops in `CanvasRenderingContext2D`). */
function rgbHex(r: number, g: number, b: number): string {
  const rb = Number.isFinite(r) ? Math.min(255, Math.max(0, Math.round(r))) : 0;
  const gb = Number.isFinite(g) ? Math.min(255, Math.max(0, Math.round(g))) : 0;
  const bb = Number.isFinite(b) ? Math.min(255, Math.max(0, Math.round(b))) : 0;
  return String.fromCharCode(
    35,
    HEX_CHAR_CODES[rb >> 4]!,
    HEX_CHAR_CODES[rb & 15]!,
    HEX_CHAR_CODES[gb >> 4]!,
    HEX_CHAR_CODES[gb & 15]!,
    HEX_CHAR_CODES[bb >> 4]!,
    HEX_CHAR_CODES[bb & 15]!,
  );
}

/** Materializes a flat QuickJS string so `nsh-js` 0.9.0 `CanvasRenderingContext2D` never drops a rope string. */
function flatStr(value: string): string {
  if (value.length === 0) return "";
  const codes = new Array<number>(value.length);
  for (let i = 0; i < value.length; i++) codes[i] = value.charCodeAt(i);
  return String.fromCharCode(...codes);
}

function clampNumber(v: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, v));
}

// ---- Canvas 3D Orbital Renderer ----------------------------------------------------------------

const LIGHT_LEN = Math.hypot(0.45, 0.78, 0.55);
const LX = 0.45 / LIGHT_LEN;
const LY = 0.78 / LIGHT_LEN;
const LZ = 0.55 / LIGHT_LEN;

function drawMesh(
  cx: CanvasRenderingContext2D,
  size: CanvasSize,
  mesh: ParsedMesh | null,
  yaw: number,
  pitch: number,
  zoom: number,
  wireframe: boolean,
  showGrid: boolean,
): void {
  const w = size.width;
  const h = size.height;
  cx.clearRect(0, 0, w, h);
  if (w < 4 || h < 4) return;

  const halfW = w * 0.5;
  const halfH = h * 0.5;
  const cosY = Math.cos(yaw);
  const sinY = Math.sin(yaw);
  const cosP = Math.cos(pitch);
  const sinP = Math.sin(pitch);
  const camDist = 3.2 / zoom;
  const focal = Math.min(w, h) * 0.85 * zoom;

  const project = (x: number, y: number, z: number): [number, number, number] | null => {
    const x1 = x * cosY + z * sinY;
    const z1 = -x * sinY + z * cosY;
    const y2 = y * cosP - z1 * sinP;
    const z2 = y * sinP + z1 * cosP;
    const depth = camDist - z2;
    if (depth <= 0.2) return null;
    const scale = focal / depth;
    return [halfW + x1 * scale, halfH - y2 * scale, z2];
  };

  if (showGrid) {
    const gridColor = flatStr(token("border"));
    cx.save();
    cx.strokeStyle = gridColor;
    cx.globalAlpha = 0.35;
    cx.lineWidth = 1;
    const floorY = -1.02;
    const span = 1.4;
    const step = 0.35;
    for (let g = -span; g <= span + 0.001; g += step) {
      const a0 = project(g, floorY, -span);
      const a1 = project(g, floorY, span);
      if (a0 && a1) {
        cx.beginPath();
        cx.moveTo(a0[0], a0[1]);
        cx.lineTo(a1[0], a1[1]);
        cx.stroke();
      }
      const b0 = project(-span, floorY, g);
      const b1 = project(span, floorY, g);
      if (b0 && b1) {
        cx.beginPath();
        cx.moveTo(b0[0], b0[1]);
        cx.lineTo(b1[0], b1[1]);
        cx.stroke();
      }
    }
    cx.restore();
  }

  if (mesh === null || mesh.triangles.length === 0) return;

  const projected: ProjectedTriangle[] = [];
  for (const tri of mesh.triangles) {
    const p0 = project(tri.x0, tri.y0, tri.z0);
    const p1 = project(tri.x1, tri.y1, tri.z1);
    const p2 = project(tri.x2, tri.y2, tri.z2);
    if (!p0 || !p1 || !p2) continue;

    const nx1 = tri.nx * cosY + tri.nz * sinY;
    const nz1 = -tri.nx * sinY + tri.nz * cosY;
    const ny2 = tri.ny * cosP - nz1 * sinP;
    const nz2 = tri.ny * sinP + nz1 * cosP;

    projected.push({
      sx0: p0[0],
      sy0: p0[1],
      sx1: p1[0],
      sy1: p1[1],
      sx2: p2[0],
      sy2: p2[1],
      avgZ: (p0[2] + p1[2] + p2[2]) / 3,
      nx: nx1,
      ny: ny2,
      nz: nz2,
      r: tri.r,
      g: tri.g,
      b: tri.b,
    });
  }

  projected.sort((a, b) => a.avgZ - b.avgZ);

  const wireStroke = flatStr(token("primary"));
  for (const tri of projected) {
    cx.beginPath();
    cx.moveTo(tri.sx0, tri.sy0);
    cx.lineTo(tri.sx1, tri.sy1);
    cx.lineTo(tri.sx2, tri.sy2);
    cx.closePath();

    if (wireframe) {
      cx.fillStyle = wireStroke;
      cx.globalAlpha = 0.1;
      cx.fill();
      cx.strokeStyle = wireStroke;
      cx.globalAlpha = 0.85;
      cx.lineWidth = 1;
      cx.stroke();
    } else {
      const ndotl = tri.nx * LX + tri.ny * LY + tri.nz * LZ;
      const diffuse = ndotl >= 0 ? ndotl : -ndotl * 0.55;
      const rim = (1 - Math.abs(tri.nz)) * 0.12;
      const rawIntensity = Math.min(1.1, 0.34 + 0.66 * diffuse + rim);
      const intensity = Number.isFinite(rawIntensity) ? rawIntensity : 0.7;
      const br = Number.isFinite(tri.r) ? tri.r : 0.62;
      const bg = Number.isFinite(tri.g) ? tri.g : 0.74;
      const bb = Number.isFinite(tri.b) ? tri.b : 0.88;
      const r = Math.round(clamp01(br * intensity) * 255);
      const g = Math.round(clamp01(bg * intensity) * 255);
      const b = Math.round(clamp01(bb * intensity) * 255);
      const fill = rgbHex(r, g, b);
      const edgeStroke = rgbHex(r * 0.78, g * 0.78, b * 0.78);
      cx.globalAlpha = 1;
      cx.fillStyle = fill;
      cx.fill();
      cx.strokeStyle = edgeStroke;
      cx.lineWidth = 0.8;
      cx.stroke();
    }
  }
}

// ---- Component ---------------------------------------------------------------------------------

export function ModelViewer(props: {
  asset?: Asset;
  projectId?: string;
  assetId?: string;
  world?: boolean;
  onStats?: (stats: ModelStats) => void;
}) {
  const libAsset = () => {
    const id = props.asset?.id ?? props.assetId;
    if (!id) return undefined;
    return library().assets.find((item) => item.id === id);
  };
  const displayName = () => props.asset?.title ?? libAsset()?.name ?? props.assetId ?? "3D";
  const filePath = () => (props.world ? props.asset?.model ?? "" : libAsset()?.path ?? props.asset?.file ?? "");
  const fileSize = () => libAsset()?.size ?? 0;
  const format = () => {
    const p = filePath();
    const dot = p.lastIndexOf(".");
    return dot >= 0 && dot < p.length - 1 ? p.slice(dot + 1).toUpperCase() : "GLB";
  };
  const isGlb = () => format() === "GLB";
  const sourceUri = () => filePath() || (props.asset?.id ?? props.assetId ?? "—");
  const openFailure = () => failureFor("viewer", filePath());

  const mesh = signal<ParsedMesh | null>(null);
  const stats = signal<ModelStats | null>(null);
  const activeSession = signal<ReturnType<typeof viewerSession> | null>(null);
  const yaw = signal(DEFAULT_YAW);
  const pitch = signal(DEFAULT_PITCH);
  const zoom = signal(DEFAULT_ZOOM);
  const rotate = signal(false);
  const wireframe = signal(false);
  const showGrid = signal(!props.world);
  const dragging = signal(false);

  let lastX: number | null = null;
  let lastY: number | null = null;

  const resetCamera = () => {
    yaw.set(DEFAULT_YAW);
    pitch.set(DEFAULT_PITCH);
    zoom.set(DEFAULT_ZOOM);
  };

  effect(() => {
    const asset = props.asset;
    const projectId = props.projectId;
    const assetId = props.assetId;
    const world = !!props.world;
    const glb = isGlb();
    const size = fileSize();

    return untracked(() => {
      mesh.set(null);
      stats.set(null);
      activeSession.set(null);

      if (!glb || size > MAX_GLB_BYTES) return;

      const targetId = asset?.id ?? assetId ?? "";
      const which: "model" | "file" | { projectId: string; assetId: string } =
        projectId !== undefined && assetId !== undefined
          ? { projectId, assetId }
          : world
            ? "model"
            : "file";

      let sessionRef: ReturnType<typeof viewerSession> | null = null;
      sessionRef = viewerSession(
        targetId,
        which,
        (payload) => {
          const msg = JSON.parse(payload) as { type?: string; base64?: string };
          if (msg.type === "model" && typeof msg.base64 === "string") {
            try {
              const parsed = parseGlb(msg.base64);
              mesh.set(parsed);
              stats.set(parsed.stats);
              sessionRef?.message(JSON.stringify({ type: "ready", stats: parsed.stats }));
            } catch (err) {
              const reason = err instanceof Error ? err.message : String(err);
              sessionRef?.message(JSON.stringify({ type: "error", error: reason }));
            }
          }
        },
        props.onStats,
      );

      activeSession.set(sessionRef);
      sessionRef.message(JSON.stringify({ type: "boot" }));
      return () => {
        sessionRef?.dispose();
      };
    });
  });

  const status = (): "loading" | "ready" | "error" => {
    if (!isGlb() || fileSize() > MAX_GLB_BYTES) return "error";
    return activeSession()?.status() ?? "loading";
  };

  const errorText = (): string => {
    if (!isGlb()) return t("project.mediaNoPreview");
    if (fileSize() > MAX_GLB_BYTES) return `${t("model.unreadable")} (${fmtBytes(fileSize())})`;
    return activeSession()?.error() ?? "";
  };

  effect(() => {
    if (!rotate() || dragging() || status() !== "ready") return;
    const timer = setInterval(() => {
      yaw.set((yaw() + 0.025) % TWO_PI);
    }, 33);
    return () => clearInterval(timer);
  });

  cleanup(() => undefined);

  const statusLabel = () => {
    if (status() === "loading") return t("model.loading");
    if (status() === "ready") return t("common.ready");
    return `${t("integrations.local.state.error")}: ${errorText()}`;
  };

  const toggleClass = (active: boolean): string =>
    `h-8 flex-row items-center gap-1.5 border px-2.5 text-xs font-medium ${
      active
        ? "border-primary bg-primary/15 text-foreground hover:bg-primary/20"
        : "border-border/80 bg-input/60 text-foreground hover:bg-accent"
    } ${round("control")} ${FOCUS} ${DISABLED}`;

  return (
    <If
      when={isGlb()}
      else={
        <View class="h-full min-h-0 w-full flex-1 justify-center gap-2 p-2" accessibilityLabel="model-viewer">
          <View
            accessibilityLabel="model-viewer-page"
            class={`w-full gap-3 border border-border/70 bg-card p-3.5 ${round("card")}`}
          >
            <View class="flex-row items-center gap-2.5">
              <GlyphTile name="Box" tone="violet" small />
              <View class="min-w-0 flex-1 gap-0.5">
                <Tip tip={fullTip(displayName())} class="min-w-0">
                  <Text class="line-clamp-1 text-sm font-medium text-foreground">{displayName()}</Text>
                </Tip>
                <Text class="text-xs text-muted-foreground">{t("project.mediaNoPreview")}</Text>
              </View>
              <Badge text={format()} tone="info" />
            </View>
            <View class="gap-1 border-t border-border/50 pt-2">
              <SummaryLine label={t("render.format")} value={format()} />
              <SummaryLine label={t("integrations.local.size")} value={fileSize() > 0 ? fmtBytes(fileSize()) : "—"} />
              <SummaryLine label={t("main.target.file")} value={sourceUri()} />
            </View>
            <View class="flex-row flex-wrap items-center justify-between gap-2 pt-0.5">
              <ActionButton
                small
                primary
                icon="ExternalLink"
                label={t("builder.pinOpen")}
                accessibilityLabel="model-viewer-open"
                disabled={filePath() === ""}
                onPress={() => openPath("viewer", filePath())}
              />
            </View>
            {openFailure() === null ? null : <ErrorBanner compact label="model-viewer-open-error" text={openFailure() ?? ""} />}
          </View>
        </View>
      }
    >
      <View class="h-full min-h-0 w-full flex-1 gap-2" accessibilityLabel="model-viewer">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text
            accessibilityLabel="model-viewer-status"
            class={`min-w-0 flex-1 text-xs ${status() === "error" ? "text-destructive" : "text-muted-foreground"}`}
          >
            {statusLabel()}
          </Text>
          <Badge text={format()} tone={status() === "error" ? "bad" : "info"} />
        </View>
        <ActionToolbar accessibilityLabel="model-viewer-controls" class="flex-row flex-wrap items-center gap-1.5">
          <ActionToolbarGroup class="flex-row flex-wrap items-center gap-1">
            <Tip tip={<HintBox text={t("model.autoRotate")} />}>
              <Button
                accessibilityLabel="viewer-rotate"
                selected={rotate()}
                disabled={status() !== "ready"}
                class={toggleClass(rotate())}
                onPress={() => rotate.set(!rotate())}
              >
                <Glyph name="RotateCw" size={12} tone={rotate() ? "primary" : "neutral"} />
                <Text class="text-xs font-medium text-foreground">{t("model.autoRotate")}</Text>
              </Button>
            </Tip>
            <Tip tip={<HintBox text={t("model.wireframe")} />}>
              <Button
                accessibilityLabel="viewer-edges"
                selected={wireframe()}
                disabled={status() !== "ready"}
                class={toggleClass(wireframe())}
                onPress={() => wireframe.set(!wireframe())}
              >
                <Glyph name="Shapes" size={12} tone={wireframe() ? "primary" : "neutral"} />
                <Text class="text-xs font-medium text-foreground">{t("model.wireframe")}</Text>
              </Button>
            </Tip>
            {props.world ? null : (
              <Tip tip={<HintBox text={t("model.grid")} />}>
                <Button
                  accessibilityLabel="viewer-grid"
                  selected={showGrid()}
                  disabled={status() !== "ready"}
                  class={toggleClass(showGrid())}
                  onPress={() => showGrid.set(!showGrid())}
                >
                  <Glyph name="Grid3x3" size={12} tone={showGrid() ? "primary" : "neutral"} />
                  <Text class="text-xs font-medium text-foreground">{t("model.grid")}</Text>
                </Button>
              </Tip>
            )}
          </ActionToolbarGroup>
          <ActionToolbarSeparator />
          <ActionToolbarGroup class="flex-row items-center gap-1">
            <IconButton
              icon="Minus"
              label="viewer-zoom-out"
              hint={`${t("builder.mediaKind.model")} −`}
              size={13}
              disabled={status() !== "ready" || zoom() <= 0.36}
              onPress={() => zoom.set(clampNumber(zoom() / 1.25, 0.35, 4.0))}
            />
            <IconButton
              icon="Plus"
              label="viewer-zoom-in"
              hint={`${t("builder.mediaKind.model")} +`}
              size={13}
              disabled={status() !== "ready" || zoom() >= 3.95}
              onPress={() => zoom.set(clampNumber(zoom() * 1.25, 0.35, 4.0))}
            />
            <IconButton
              icon="RotateCcw"
              label="viewer-reset"
              hint={t("model.reset")}
              size={13}
              disabled={status() !== "ready"}
              onPress={resetCamera}
            />
          </ActionToolbarGroup>
          <ActionToolbarSeparator />
          <ActionToolbarGroup class="flex-row items-center gap-1">
            <ActionButton
              small
              icon="ExternalLink"
              label={t("builder.pinOpen")}
              accessibilityLabel="model-viewer-open"
              disabled={filePath() === ""}
              onPress={() => openPath("viewer", filePath())}
            />
          </ActionToolbarGroup>
        </ActionToolbar>
        <View class={`relative min-h-40 w-full flex-1 overflow-hidden border border-border/70 bg-background/60 ${round("card")}`}>
          <Canvas
            accessibilityLabel="model-viewer-page"
            class="h-full w-full"
            style={{ cursor: dragging() ? "grabbing" : "grab" }}
            onStartShouldSetResponder={() => status() === "ready"}
            onMoveShouldSetResponder={() => status() === "ready"}
            onResponderTerminationRequest={() => false}
            onResponderGrant={(event) => {
              dragging.set(true);
              lastX = event.pageX;
              lastY = event.pageY;
            }}
            onResponderMove={(event) => {
              if (lastX === null || lastY === null) {
                lastX = event.pageX;
                lastY = event.pageY;
                return;
              }
              const dx = event.pageX - lastX;
              const dy = event.pageY - lastY;
              lastX = event.pageX;
              lastY = event.pageY;
              yaw.set(((yaw() - dx * 0.01) % TWO_PI + TWO_PI) % TWO_PI);
              pitch.set(clampNumber(pitch() + dy * 0.01, -1.45, 1.45));
            }}
            onResponderRelease={() => {
              dragging.set(false);
              lastX = null;
              lastY = null;
            }}
            onResponderTerminate={() => {
              dragging.set(false);
              lastX = null;
              lastY = null;
            }}
            onWheel={(event) => {
              if (status() !== "ready") return;
              const delta = event.deltaMode === "lines" ? event.delta.y * 16 : event.delta.y;
              zoom.set(clampNumber(zoom() * Math.exp(-delta * 0.002), 0.35, 4.0));
            }}
            draw={(cx, size) => drawMesh(cx, size, mesh(), yaw(), pitch(), zoom(), wireframe(), showGrid())}
          />
          {status() === "loading" ? (
            <View class="absolute inset-0 items-center justify-center gap-2 bg-background/50" style={{ pointerEvents: "none" }}>
              <Glyph name="Loader2" size={24} color="muted-foreground" />
              <Text class="text-xs text-muted-foreground">{t("model.loading")}</Text>
            </View>
          ) : status() === "error" ? (
            <View class="absolute inset-0 items-center justify-center gap-3 p-4">
              <GlyphTile name="Box" tone="rose" small />
              <ErrorBanner compact label="model-viewer-load-error" text={errorText()} />
              <ActionButton
                small
                primary
                icon="ExternalLink"
                label={t("builder.pinOpen")}
                disabled={filePath() === ""}
                onPress={() => openPath("viewer", filePath())}
              />
            </View>
          ) : null}
        </View>
        {stats() !== null ? (
          <View class="flex-row flex-wrap items-center justify-between gap-2 px-1" accessibilityLabel="model-viewer-stats">
            <View class="flex-row flex-wrap items-center gap-3">
              <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("model.vertices")}: ${fmtInt(stats()!.vertices)}`}</Text>
              <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("model.faces")}: ${fmtInt(stats()!.triangles)}`}</Text>
              <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${t("model.animations")}: ${fmtInt(stats()!.animations)}`}</Text>
            </View>
          </View>
        ) : null}
        {openFailure() === null ? null : <ErrorBanner compact label="model-viewer-open-error" text={openFailure() ?? ""} />}
      </View>
    </If>
  );
}

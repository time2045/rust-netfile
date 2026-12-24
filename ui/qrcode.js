// 轻量原生 QR Code 生成器（ISO/IEC 18004，Version 1-6，纠错等级 L，Byte 模式），零外部依赖

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
{
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
}

function gfMul(a, b) {
  return a === 0 || b === 0 ? 0 : GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsPoly(deg) {
  let poly = [1];
  for (let i = 0; i < deg; i++) {
    const next = new Array(poly.length + 1).fill(0);
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], GF_EXP[i]);
    }
    poly = next;
  }
  return poly;
}

function rsEncode(data, ecLen) {
  const gen = rsPoly(ecLen);
  const rem = new Uint8Array(ecLen);
  for (const byte of data) {
    const factor = byte ^ rem[0];
    for (let i = 0; i < ecLen - 1; i++) rem[i] = rem[i + 1];
    rem[ecLen - 1] = 0;
    for (let i = 0; i < ecLen; i++) rem[i] ^= gfMul(gen[i + 1], factor);
  }
  return rem;
}

// [version, size, totalDataBytes, ecBytesPerBlock, blocks, alignmentPos]
const VERSIONS = [
  [1, 21, 19, 7, 1, []],
  [2, 25, 34, 10, 1, [6, 18]],
  [3, 29, 55, 15, 1, [6, 22]],
  [4, 33, 80, 20, 1, [6, 26]],
  [5, 37, 108, 26, 1, [6, 30]],
  [6, 41, 136, 18, 2, [6, 34]],
];

function encodeMatrix(text) {
  const bytes = new TextEncoder().encode(text);
  const spec = VERSIONS.find((v) => bytes.length + 2 <= v[2]);
  if (!spec) throw new Error("地址过长，无法生成二维码");
  const [, size, totalData, ecPerBlock, blocks, alignPos] = spec;

  const bits = [];
  const pushBits = (val, len) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1);
  };
  pushBits(0b0100, 4); // Byte mode
  pushBits(bytes.length, 8);
  for (const b of bytes) pushBits(b, 8);
  const maxBits = totalData * 8;
  for (let i = 0; i < 4 && bits.length < maxBits; i++) bits.push(0);
  while (bits.length % 8 !== 0) bits.push(0);
  const dataBytes = [];
  for (let i = 0; i < bits.length; i += 8) {
    let v = 0;
    for (let j = 0; j < 8; j++) v = (v << 1) | bits[i + j];
    dataBytes.push(v);
  }
  const pad = [0xec, 0x11];
  let pi = 0;
  while (dataBytes.length < totalData) dataBytes.push(pad[pi++ & 1]);

  // Split into blocks and interleave
  const blockSize = totalData / blocks;
  const dataBlocks = [];
  const ecBlocks = [];
  for (let b = 0; b < blocks; b++) {
    const slice = dataBytes.slice(b * blockSize, (b + 1) * blockSize);
    dataBlocks.push(slice);
    ecBlocks.push(rsEncode(slice, ecPerBlock));
  }
  const codewords = [];
  for (let i = 0; i < blockSize; i++) {
    for (let b = 0; b < blocks; b++) codewords.push(dataBlocks[b][i]);
  }
  for (let i = 0; i < ecPerBlock; i++) {
    for (let b = 0; b < blocks; b++) codewords.push(ecBlocks[b][i]);
  }

  const mat = Array.from({ length: size }, () => new Int8Array(size));
  const reserved = Array.from({ length: size }, () => new Uint8Array(size));
  const set = (r, c, v) => {
    if (r < 0 || c < 0 || r >= size || c >= size) return;
    mat[r][c] = v ? 1 : 0;
    reserved[r][c] = 1;
  };

  // Finder patterns + separators
  const drawFinder = (r0, c0) => {
    for (let dr = -1; dr <= 7; dr++) {
      for (let dc = -1; dc <= 7; dc++) {
        const inOuter = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
        const onBorder = dr === 0 || dr === 6 || dc === 0 || dc === 6;
        const inInner = dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4;
        set(r0 + dr, c0 + dc, inOuter && (onBorder || inInner));
      }
    }
  };
  drawFinder(0, 0);
  drawFinder(0, size - 7);
  drawFinder(size - 7, 0);

  // Alignment patterns
  for (const r of alignPos) {
    for (const c of alignPos) {
      if (reserved[r][c]) continue;
      for (let dr = -2; dr <= 2; dr++) {
        for (let dc = -2; dc <= 2; dc++) {
          const dark = Math.max(Math.abs(dr), Math.abs(dc)) !== 1;
          set(r + dr, c + dc, dark);
        }
      }
    }
  }

  // Timing patterns
  for (let i = 8; i < size - 8; i++) {
    if (!reserved[6][i]) set(6, i, (i & 1) === 0);
    if (!reserved[i][6]) set(i, 6, (i & 1) === 0);
  }

  // Dark module & reserve format info
  set(size - 8, 8, 1);
  for (let i = 0; i < 9; i++) {
    if (!reserved[8][i]) reserved[8][i] = 1;
    if (!reserved[i][8]) reserved[i][8] = 1;
  }
  for (let i = 0; i < 8; i++) {
    reserved[8][size - 1 - i] = 1;
    reserved[size - 1 - i][8] = 1;
  }

  // Place raw unmasked data bits first
  const rawMat = mat.map((row) => Int8Array.from(row));
  let bitIdx = 0;
  let upward = true;
  for (let col = size - 1; col > 0; col -= 2) {
    if (col === 6) col--;
    for (let step = 0; step < size; step++) {
      const r = upward ? size - 1 - step : step;
      for (let dc = 0; dc < 2; dc++) {
        const c = col - dc;
        if (reserved[r][c]) continue;
        let bit = 0;
        if (bitIdx < codewords.length * 8) {
          bit = (codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1;
          bitIdx++;
        }
        rawMat[r][c] = bit;
      }
    }
    upward = !upward;
  }

  // ISO/IEC 18004 EC Level L format info for masks 0..7
  const FORMAT_L = [0x77c4, 0x72f3, 0x7daa, 0x789d, 0x662f, 0x6318, 0x6c41, 0x6976];
  const maskFn = (m, r, c) => {
    switch (m) {
      case 0: return ((r + c) & 1) === 0;
      case 1: return (r & 1) === 0;
      case 2: return c % 3 === 0;
      case 3: return (r + c) % 3 === 0;
      case 4: return (((r >>> 1) + Math.floor(c / 3)) & 1) === 0;
      case 5: return ((r * c) & 1) + ((r * c) % 3) === 0;
      case 6: return ((((r * c) & 1) + ((r * c) % 3)) & 1) === 0;
      default: return ((((r + c) & 1) + ((r * c) % 3)) & 1) === 0;
    }
  };
  const penalty = (m) => {
    let score = 0;
    let dark = 0;
    for (let r = 0; r < size; r++) {
      let runR = 1;
      let runC = 1;
      for (let c = 0; c < size; c++) {
        if (m[r][c]) dark++;
        if (c > 0) {
          if (m[r][c] === m[r][c - 1]) runR++;
          else { if (runR >= 5) score += runR - 2; runR = 1; }
          if (m[c][r] === m[c - 1][r]) runC++;
          else { if (runC >= 5) score += runC - 2; runC = 1; }
        }
        if (r > 0 && c > 0) {
          const v = m[r][c];
          if (v === m[r - 1][c] && v === m[r][c - 1] && v === m[r - 1][c - 1]) score += 3;
        }
      }
      if (runR >= 5) score += runR - 2;
      if (runC >= 5) score += runC - 2;
    }
    score += Math.floor(Math.abs((dark * 100) / (size * size) - 50) / 5) * 10;
    return score;
  };

  let bestMat = null;
  let bestScore = Infinity;
  for (let mask = 0; mask < 8; mask++) {
    const cand = rawMat.map((row) => Int8Array.from(row));
    for (let r = 0; r < size; r++) {
      for (let c = 0; c < size; c++) {
        if (!reserved[r][c] && maskFn(mask, r, c)) cand[r][c] ^= 1;
      }
    }
    const format = FORMAT_L[mask];
    for (let i = 0; i < 15; i++) {
      const bit = (format >>> i) & 1;
      if (i < 6) cand[i][8] = bit;
      else if (i < 8) cand[i + 1][8] = bit;
      else cand[size - 15 + i][8] = bit;

      if (i < 8) cand[8][size - 1 - i] = bit;
      else if (i < 9) cand[8][15 - i] = bit;
      else cand[8][14 - i] = bit;
    }
    const s = penalty(cand);
    if (s < bestScore) {
      bestScore = s;
      bestMat = cand;
    }
  }

  return bestMat;
}

export function createQrSvg(text, px = 200) {
  const mat = encodeMatrix(text);
  const size = mat.length;
  const quiet = 3;
  const total = size + quiet * 2;
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", `0 0 ${total} ${total}`);
  svg.setAttribute("width", String(px));
  svg.setAttribute("height", String(px));
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", text);

  const bg = document.createElementNS(ns, "rect");
  bg.setAttribute("width", String(total));
  bg.setAttribute("height", String(total));
  bg.setAttribute("fill", "#ffffff");
  svg.appendChild(bg);

  let d = "";
  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      if (mat[r][c]) d += `M${c + quiet},${r + quiet}h1v1h-1z`;
    }
  }
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", d);
  path.setAttribute("fill", "#0f172a");
  svg.appendChild(path);
  return svg;
}

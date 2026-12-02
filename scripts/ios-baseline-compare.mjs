#!/usr/bin/env node
import { readFile, writeFile } from "node:fs/promises";
import { withChrome } from "./development/popup-baseline-browser.mjs";

// Runs in the same local Chrome harness as the desktop baseline comparator.
async function comparePngs(before, after) {
  // Read the texture directly to preserve RGBA samples. 2D canvas round-trips premultiply alpha.
  const gl = new OffscreenCanvas(1, 1).getContext("webgl2");
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  const framebuffer = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);

  async function decode(base64) {
    const blob = new Blob([Uint8Array.fromBase64(base64)], { type: "image/png" });
    const bitmap = await createImageBitmap(blob, { colorSpaceConversion: "none", premultiplyAlpha: "none" });
    const { width, height } = bitmap;
    const rgba = new Uint8Array(width * height * 4);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, bitmap);
    bitmap.close();
    gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
    const error = gl.getError();
    if (error !== gl.NO_ERROR) throw new Error(`Could not read PNG pixels (WebGL error ${error})`);
    return { width, height, pixels: new Uint32Array(rgba.buffer) };
  }

  const base = await decode(before);
  const candidate = await decode(after);
  gl.deleteFramebuffer(framebuffer);
  gl.deleteTexture(texture);
  const width = Math.max(base.width, candidate.width);
  const height = Math.max(base.height, candidate.height);
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d");
  const heatmap = context.createImageData(width, height);
  let count = 0;
  let left = width;
  let top = height;
  let right = -1;
  let bottom = -1;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const i = (y * width + x) * 4;
      heatmap.data[i + 3] = 255;
      const old = x < base.width ? base.pixels[y * base.width + x] : undefined;
      const next = x < candidate.width ? candidate.pixels[y * candidate.width + x] : undefined;
      if (old === next) continue;
      heatmap.data[i] = 255;
      heatmap.data[i + 2] = 255;
      count++;
      left = Math.min(left, x);
      top = Math.min(top, y);
      right = Math.max(right, x);
      bottom = Math.max(bottom, y);
    }
  }
  context.putImageData(heatmap, 0, 0);
  const png = await canvas.convertToBlob();
  return {
    baseSize: `${base.width}x${base.height}`,
    candidateSize: `${candidate.width}x${candidate.height}`,
    count,
    box: count ? `x=${left} y=${top} width=${right - left + 1} height=${bottom - top + 1}` : "none",
    heatmap: new Uint8Array(await png.arrayBuffer()).toBase64(),
  };
}

async function main([basePath, candidatePath, heatmapPath]) {
  const [base, candidate] = await Promise.all([readFile(basePath), readFile(candidatePath)]);
  const args = [base, candidate].map(png => JSON.stringify(png.toString("base64"))).join(", ");
  const result = await withChrome(({ evaluate }) => evaluate(`(${comparePngs})(${args})`));
  await writeFile(heatmapPath, Buffer.from(result.heatmap, "base64"));
  const differentSize = result.baseSize !== result.candidateSize;
  if (differentSize) console.log(`Size mismatch: ${result.baseSize} vs ${result.candidateSize}`);
  console.log(`${result.count} changed ${result.count === 1 ? "pixel" : "pixels"}, box ${result.box} (device pixels)`);
  console.log(`Heatmap: ${heatmapPath}`);
  return result.count > 0 ? 1 : 0;
}

const paths = process.argv.slice(2);
try {
  if (paths.length !== 3) {
    throw new Error("Usage: node scripts/ios-baseline-compare.mjs BASE.png CANDIDATE.png HEATMAP.png");
  }
  process.exitCode = await main(paths);
} catch (error) {
  console.error(error.message);
  process.exitCode = 2;
}

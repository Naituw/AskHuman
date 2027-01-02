export function rippleRadius(width: number, height: number, x: number, y: number): number {
  return Math.hypot(Math.max(x, width - x), Math.max(y, height - y)) * 1.05;
}

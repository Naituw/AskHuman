export interface CanvasPosition { canvas?: { left: number } | null; sidebarWidth: number }
export function inboxVisibleLeft(layout: CanvasPosition | null) {
  if (!layout?.canvas) return 0;
  return layout.canvas.left - layout.sidebarWidth - (layout.sidebarWidth > 0 ? 6 : 0);
}
// Wry/macOS reports draggingLocation in window points, even though the IPC type says physical.
// A fixed canvas starts outside the window, so native drag locations need one origin translation.
export function inboxDropPoint(x: number, y: number, layout: CanvasPosition): [number, number] {
  return [x + inboxVisibleLeft(layout), y];
}

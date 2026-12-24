export function dockBounds(available: number) {
  const max = Math.max(0, available - Math.min(120, available * 0.4));
  return { min: Math.min(160, max), max };
}
export function clampDockHeight(height: number, available: number) {
  const { min, max } = dockBounds(available);
  return Math.round(Math.min(max, Math.max(min, Number.isFinite(height) ? height : min)));
}

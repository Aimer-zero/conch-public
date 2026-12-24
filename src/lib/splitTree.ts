export type SplitDirection = "horizontal" | "vertical";

export type SplitNode =
  | { type: "leaf"; tabId: string }
  | {
      type: "split";
      id: string;
      direction: SplitDirection;
      ratio: number;
      first: SplitNode;
      second: SplitNode;
    };

export interface LayoutRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface SplitHandleRect {
  id: string;
  direction: SplitDirection;
  ratio: number;
  parentRect: LayoutRect;
  x: number;
  y: number;
  w: number;
  h: number;
}

export const MIN_SPLIT_RATIO = 0.15;
export const MAX_SPLIT_RATIO = 0.85;

let splitCounter = 0;

export function clampSplitRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return 0.5;
  return Math.max(MIN_SPLIT_RATIO, Math.min(MAX_SPLIT_RATIO, Number(ratio.toFixed(4))));
}

function createSplitId(targetTabId: string, newTabId: string): string {
  splitCounter += 1;
  return `split-${targetTabId}-${newTabId}-${splitCounter}`;
}

export function splitLeaf(
  tree: SplitNode,
  targetTabId: string,
  newTabId: string,
  direction: SplitDirection,
  splitId?: string,
): SplitNode {
  if (targetTabId === newTabId) return tree;
  if (tree.type === "leaf") {
    if (tree.tabId !== targetTabId) return tree;
    return {
      type: "split",
      id: splitId ?? createSplitId(targetTabId, newTabId),
      direction,
      ratio: 0.5,
      first: { type: "leaf", tabId: targetTabId },
      second: { type: "leaf", tabId: newTabId },
    };
  }
  const nextFirst = splitLeaf(tree.first, targetTabId, newTabId, direction, splitId);
  if (nextFirst !== tree.first) {
    return { ...tree, first: nextFirst };
  }
  const nextSecond = splitLeaf(tree.second, targetTabId, newTabId, direction, splitId);
  if (nextSecond !== tree.second) {
    return { ...tree, second: nextSecond };
  }
  return tree;
}

export function replaceLeaf(tree: SplitNode, oldTabId: string, newTabId: string): SplitNode {
  if (oldTabId === newTabId) return tree;
  if (tree.type === "leaf") {
    return tree.tabId === oldTabId ? { type: "leaf", tabId: newTabId } : tree;
  }
  const nextFirst = replaceLeaf(tree.first, oldTabId, newTabId);
  const nextSecond = replaceLeaf(tree.second, oldTabId, newTabId);
  if (nextFirst === tree.first && nextSecond === tree.second) return tree;
  return { ...tree, first: nextFirst, second: nextSecond };
}

export function removeLeaf(tree: SplitNode, tabId: string): SplitNode | null {
  if (tree.type === "leaf") {
    return tree.tabId === tabId ? null : tree;
  }
  const nextFirst = removeLeaf(tree.first, tabId);
  const nextSecond = removeLeaf(tree.second, tabId);
  if (nextFirst === null && nextSecond === null) return null;
  if (nextFirst === null) return nextSecond;
  if (nextSecond === null) return nextFirst;
  if (nextFirst === tree.first && nextSecond === tree.second) return tree;
  return { ...tree, first: nextFirst, second: nextSecond };
}

export function resizeSplit(tree: SplitNode, splitId: string, ratio: number): SplitNode {
  if (tree.type === "leaf") return tree;
  if (tree.id === splitId) {
    const clamped = clampSplitRatio(ratio);
    return clamped === tree.ratio ? tree : { ...tree, ratio: clamped };
  }
  const nextFirst = resizeSplit(tree.first, splitId, ratio);
  if (nextFirst !== tree.first) return { ...tree, first: nextFirst };
  const nextSecond = resizeSplit(tree.second, splitId, ratio);
  if (nextSecond !== tree.second) return { ...tree, second: nextSecond };
  return tree;
}

export function listLeafIds(tree: SplitNode | null | undefined): string[] {
  if (!tree) return [];
  if (tree.type === "leaf") return [tree.tabId];
  return [...listLeafIds(tree.first), ...listLeafIds(tree.second)];
}

function containsLeaf(node: SplitNode, tabId: string): boolean {
  if (node.type === "leaf") return node.tabId === tabId;
  return containsLeaf(node.first, tabId) || containsLeaf(node.second, tabId);
}

export function findSiblingTabId(tree: SplitNode | null | undefined, tabId: string): string | null {
  if (!tree || tree.type === "leaf") return null;
  if (tree.first.type === "leaf" && tree.first.tabId === tabId) {
    return listLeafIds(tree.second)[0] ?? null;
  }
  if (tree.second.type === "leaf" && tree.second.tabId === tabId) {
    const firstLeaves = listLeafIds(tree.first);
    return firstLeaves[firstLeaves.length - 1] ?? null;
  }
  if (containsLeaf(tree.first, tabId)) {
    return findSiblingTabId(tree.first, tabId) ?? listLeafIds(tree.second)[0] ?? null;
  }
  if (containsLeaf(tree.second, tabId)) {
    const nested = findSiblingTabId(tree.second, tabId);
    if (nested) return nested;
    const firstLeaves = listLeafIds(tree.first);
    return firstLeaves[firstLeaves.length - 1] ?? null;
  }
  return null;
}

export function remapTreeTabIds(
  tree: SplitNode,
  mapId: (id: string) => string | undefined,
): SplitNode | null {
  if (tree.type === "leaf") {
    const nextId = mapId(tree.tabId);
    return nextId ? { type: "leaf", tabId: nextId } : null;
  }
  const first = remapTreeTabIds(tree.first, mapId);
  const second = remapTreeTabIds(tree.second, mapId);
  if (!first && !second) return null;
  if (!first) return second;
  if (!second) return first;
  return { ...tree, id: `split-${crypto.randomUUID().slice(0, 8)}`, first, second };
}

function sanitizeNode(
  raw: unknown,
  validSet: Set<string>,
  seenLeaves: Set<string>,
  seenSplits: Set<string>,
  depth: number,
): SplitNode | null {
  if (depth > 16 || !raw || typeof raw !== "object") return null;
  const candidate = raw as Record<string, unknown>;
  if (candidate.type === "leaf") {
    if (
      typeof candidate.tabId !== "string" ||
      !validSet.has(candidate.tabId) ||
      seenLeaves.has(candidate.tabId)
    ) {
      return null;
    }
    seenLeaves.add(candidate.tabId);
    return { type: "leaf", tabId: candidate.tabId };
  }
  if (candidate.type === "split") {
    const first = sanitizeNode(candidate.first, validSet, seenLeaves, seenSplits, depth + 1);
    const second = sanitizeNode(candidate.second, validSet, seenLeaves, seenSplits, depth + 1);
    if (!first && !second) return null;
    if (!first) return second;
    if (!second) return first;
    const rawId =
      typeof candidate.id === "string" && /^[\w-]{1,80}$/.test(candidate.id) && !seenSplits.has(candidate.id)
        ? candidate.id
        : createSplitId("norm", "s");
    seenSplits.add(rawId);
    const direction: SplitDirection = candidate.direction === "vertical" ? "vertical" : "horizontal";
    const ratio = clampSplitRatio(typeof candidate.ratio === "number" ? candidate.ratio : 0.5);
    return { type: "split", id: rawId, direction, ratio, first, second };
  }
  return null;
}

export function normalizeTree(
  tree: SplitNode | null | undefined,
  validTabIds: string[],
  fallbackDirection: SplitDirection = "horizontal",
): SplitNode | null {
  const uniqueIds = [...new Set(validTabIds.filter((id) => typeof id === "string" && id.length > 0))];
  if (uniqueIds.length === 0) return null;
  const validSet = new Set(uniqueIds);
  const seenLeaves = new Set<string>();
  const seenSplits = new Set<string>();
  let normalized = sanitizeNode(tree, validSet, seenLeaves, seenSplits, 0);
  const missing = uniqueIds.filter((id) => !seenLeaves.has(id));
  for (const id of missing) {
    if (!normalized) {
      normalized = { type: "leaf", tabId: id };
    } else {
      const leaves = listLeafIds(normalized);
      const anchor = leaves[leaves.length - 1];
      normalized = splitLeaf(normalized, anchor, id, fallbackDirection);
    }
  }
  return normalized;
}

export function computeSplitLayout(
  tree: SplitNode,
  bounds: LayoutRect = { x: 0, y: 0, w: 100, h: 100 },
): { leaves: Record<string, LayoutRect>; handles: SplitHandleRect[] } {
  const leaves: Record<string, LayoutRect> = {};
  const handles: SplitHandleRect[] = [];

  const visit = (node: SplitNode, rect: LayoutRect) => {
    if (node.type === "leaf") {
      leaves[node.tabId] = rect;
      return;
    }
    const ratio = clampSplitRatio(node.ratio);
    if (node.direction === "horizontal") {
      const firstW = rect.w * ratio;
      const secondW = rect.w - firstW;
      handles.push({
        id: node.id,
        direction: "horizontal",
        ratio,
        parentRect: rect,
        x: rect.x + firstW,
        y: rect.y,
        w: 0,
        h: rect.h,
      });
      visit(node.first, { x: rect.x, y: rect.y, w: firstW, h: rect.h });
      visit(node.second, { x: rect.x + firstW, y: rect.y, w: secondW, h: rect.h });
    } else {
      const firstH = rect.h * ratio;
      const secondH = rect.h - firstH;
      handles.push({
        id: node.id,
        direction: "vertical",
        ratio,
        parentRect: rect,
        x: rect.x,
        y: rect.y + firstH,
        w: rect.w,
        h: 0,
      });
      visit(node.first, { x: rect.x, y: rect.y, w: rect.w, h: firstH });
      visit(node.second, { x: rect.x, y: rect.y + firstH, w: rect.w, h: secondH });
    }
  };

  visit(tree, bounds);
  return { leaves, handles };
}

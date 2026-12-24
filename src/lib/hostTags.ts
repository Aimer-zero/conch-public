export type HostColorTag = "" | "red" | "amber" | "emerald" | "sky" | "violet" | "rose";

export const HOST_COLOR_KEY = "conch.host.color.v1";
export const HOST_COLOR_EVENT = "conch-host-color-changed";

export const HOST_COLOR_ORDER: HostColorTag[] = ["", "red", "amber", "emerald", "sky", "violet", "rose"];

export interface HostColorMeta {
  id: Exclude<HostColorTag, "">;
  label: string;
  swatchClass: string;
  badgeClass: string;
  barClass: string;
  ringClass: string;
}

export const HOST_COLOR_META: Record<Exclude<HostColorTag, "">, HostColorMeta> = {
  red: {
    id: "red",
    label: "红色",
    swatchClass: "bg-red-500",
    badgeClass: "bg-red-500/20 text-red-300 border border-red-500/40",
    barClass: "bg-red-500",
    ringClass: "ring-red-400/70",
  },
  amber: {
    id: "amber",
    label: "琥珀",
    swatchClass: "bg-amber-400",
    badgeClass: "bg-amber-500/20 text-amber-300 border border-amber-500/40",
    barClass: "bg-amber-400",
    ringClass: "ring-amber-300/70",
  },
  emerald: {
    id: "emerald",
    label: "翠绿",
    swatchClass: "bg-emerald-400",
    badgeClass: "bg-emerald-500/20 text-emerald-300 border border-emerald-500/40",
    barClass: "bg-emerald-400",
    ringClass: "ring-emerald-300/70",
  },
  sky: {
    id: "sky",
    label: "天蓝",
    swatchClass: "bg-sky-400",
    badgeClass: "bg-sky-500/20 text-sky-300 border border-sky-500/40",
    barClass: "bg-sky-400",
    ringClass: "ring-sky-300/70",
  },
  violet: {
    id: "violet",
    label: "紫罗兰",
    swatchClass: "bg-violet-400",
    badgeClass: "bg-violet-500/20 text-violet-300 border border-violet-500/40",
    barClass: "bg-violet-400",
    ringClass: "ring-violet-300/70",
  },
  rose: {
    id: "rose",
    label: "玫红",
    swatchClass: "bg-rose-400",
    badgeClass: "bg-rose-500/20 text-rose-300 border border-rose-500/40",
    barClass: "bg-rose-400",
    ringClass: "ring-rose-300/70",
  },
};

const VALID_COLORS = new Set<string>(["red", "amber", "emerald", "sky", "violet", "rose"]);

let cachedColorRaw: string | null | undefined;
let cachedColorMap: Record<string, HostColorTag> = {};

function readColorMap(): Record<string, HostColorTag> {
  try {
    const raw = localStorage.getItem(HOST_COLOR_KEY);
    if (raw === cachedColorRaw) return cachedColorMap;
    if (!raw) {
      cachedColorRaw = raw;
      cachedColorMap = {};
      return cachedColorMap;
    }
    const parsed = JSON.parse(raw);
    cachedColorRaw = raw;
    cachedColorMap = parsed && typeof parsed === "object" ? parsed : {};
    return cachedColorMap;
  } catch {
    return {};
  }
}

export function getHostColor(hostId: number | undefined): HostColorTag {
  if (hostId === undefined) return "";
  const val = readColorMap()[String(hostId)];
  return typeof val === "string" && VALID_COLORS.has(val) ? (val as HostColorTag) : "";
}

export function setHostColor(hostId: number, color: HostColorTag): void {
  const map = { ...readColorMap() };
  if (!color) delete map[String(hostId)];
  else if (VALID_COLORS.has(color)) map[String(hostId)] = color;
  else return;
  try {
    const serialized = JSON.stringify(map);
    localStorage.setItem(HOST_COLOR_KEY, serialized);
    cachedColorRaw = serialized;
    cachedColorMap = map;
  } catch {
    cachedColorRaw = undefined;
    /* ignore storage quota errors */
  }
  window.dispatchEvent(new Event(HOST_COLOR_EVENT));
}

export function nextHostColor(current: HostColorTag): HostColorTag {
  const idx = HOST_COLOR_ORDER.indexOf(current);
  return HOST_COLOR_ORDER[(idx + 1) % HOST_COLOR_ORDER.length];
}

export function deleteHostColor(hostId: number): void {
  const map = { ...readColorMap() };
  const key = String(hostId);
  if (!(key in map)) return;
  delete map[key];
  try {
    const serialized = JSON.stringify(map);
    localStorage.setItem(HOST_COLOR_KEY, serialized);
    cachedColorRaw = serialized;
    cachedColorMap = map;
  } catch {
    cachedColorRaw = undefined;
    /* ignore storage quota errors */
  }
  window.dispatchEvent(new Event(HOST_COLOR_EVENT));
}

export function pruneHostColors(validHostIds: Iterable<number>): void {
  const valid = new Set(Array.from(validHostIds, (id) => String(id)));
  const map = readColorMap();
  let changed = false;
  for (const key of Object.keys(map)) {
    if (!valid.has(key)) {
      delete map[key];
      changed = true;
    }
  }
  if (!changed) return;
  try {
    localStorage.setItem(HOST_COLOR_KEY, JSON.stringify(map));
  } catch {
    /* ignore storage quota errors */
  }
  window.dispatchEvent(new Event(HOST_COLOR_EVENT));
}

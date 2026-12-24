import { tr } from "./i18n";
import type { ScheduleKind } from "./ipc";

export type ScheduleBuilderMode = "interval" | "daily" | "weekly" | "monthly" | "cron" | "once";
export type IntervalUnit = "minutes" | "hours" | "days";

export function parseOnceTimestamp(expr: string): number | null {
  const t = expr.trim();
  if (!t) return null;
  if (/^\d{9,12}$/.test(t)) {
    const n = Number.parseInt(t, 10);
    return Number.isFinite(n) && n > 1_577_836_800 ? n : null;
  }
  const m = t.match(/^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2}))?$/);
  if (!m) return null;
  const dt = new Date(
    Number(m[1]),
    Number(m[2]) - 1,
    Number(m[3]),
    Number(m[4]),
    Number(m[5]),
    Number(m[6] ?? 0),
    0,
  );
  if (Number.isNaN(dt.getTime())) return null;
  const ts = Math.floor(dt.getTime() / 1000);
  return ts > 1_577_836_800 ? ts : null;
}

export function formatLocalDateTimeInput(unixSecs: number): string {
  const dt = new Date(unixSecs * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${dt.getFullYear()}-${p(dt.getMonth() + 1)}-${p(dt.getDate())}T${p(dt.getHours())}:${p(dt.getMinutes())}`;
}

export interface ParsedCronFieldError {
  fieldIndex: number; // 0..4, or -1 for overall expression
  message: string;
}

export interface LocalSchedulePreview {
  valid: boolean;
  error: string | null;
  fieldError: ParsedCronFieldError | null;
  normalizedExpr: string | null;
  timezone: string;
  nextRuns: number[]; // unix seconds
}

const MONTH_ALIASES: Record<string, number> = {
  JAN: 1,
  FEB: 2,
  MAR: 3,
  APR: 4,
  MAY: 5,
  JUN: 6,
  JUL: 7,
  AUG: 8,
  SEP: 9,
  OCT: 10,
  NOV: 11,
  DEC: 12,
};

const DOW_ALIASES: Record<string, number> = {
  SUN: 0,
  MON: 1,
  TUE: 2,
  WED: 3,
  THU: 4,
  FRI: 5,
  SAT: 6,
};

const DOW_ZH = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
const DOW_EN = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export function expandCronMacro(expr: string): string {
  const t = expr.trim();
  const lower = t.toLowerCase();
  if (lower === "@hourly") return "0 * * * *";
  if (lower === "@daily" || lower === "@midnight") return "0 0 * * *";
  if (lower === "@weekly") return "0 0 * * 0";
  if (lower === "@monthly") return "0 0 1 * *";
  if (lower === "@yearly" || lower === "@annually") return "0 0 1 1 *";
  return t;
}

export function getLocalTimezoneLabel(): string {
  const offsetMins = -new Date().getTimezoneOffset();
  if (offsetMins === 0) return "UTC";
  const sign = offsetMins > 0 ? "+" : "-";
  const abs = Math.abs(offsetMins);
  const h = Math.floor(abs / 60);
  const m = abs % 60;
  return m === 0 ? `UTC${sign}${h}` : `UTC${sign}${h}:${String(m).padStart(2, "0")}`;
}

function parseToken(raw: string, aliases?: Record<string, number>): number | null {
  const t = raw.trim();
  if (/^\d+$/.test(t)) return Number.parseInt(t, 10);
  if (aliases) {
    const mapped = aliases[t.toUpperCase()];
    if (mapped !== undefined) return mapped;
  }
  return null;
}

function parseField(
  field: string,
  min: number,
  max: number,
  mapSevenToZero: boolean,
  aliases: Record<string, number> | undefined,
  en: boolean,
): { values: Set<number> } | { error: string } {
  const f = field.trim();
  if (!f) return { error: tr(en, "scheduler.cronFieldIsEmpty") };
  const values = new Set<number>();
  const upperBound = mapSevenToZero ? Math.max(max, 7) : max;

  for (const rawPart of f.split(",")) {
    const part = rawPart.trim();
    if (!part) return { error: tr(en, "scheduler.emptyItemIn", { field }) };
    const slashIdx = part.indexOf("/");
    let rangePart = part;
    let step = 1;
    if (slashIdx >= 0) {
      rangePart = part.slice(0, slashIdx).trim();
      const stepRaw = part.slice(slashIdx + 1).trim();
      if (!/^\d+$/.test(stepRaw)) {
        return { error: tr(en, "scheduler.invalidStep", { part }) };
      }
      step = Number.parseInt(stepRaw, 10);
      if (step <= 0) {
        return { error: tr(en, "scheduler.stepMustBe0In", { part }) };
      }
    }

    let start: number;
    let end: number;
    if (rangePart === "*") {
      start = min;
      end = max;
    } else if (rangePart.includes("-")) {
      const segs = rangePart.split("-");
      if (segs.length !== 2) {
        return { error: tr(en, "scheduler.invalidRange", { part }) };
      }
      const a = parseToken(segs[0], aliases);
      const b = parseToken(segs[1], aliases);
      if (a === null || b === null) {
        return { error: tr(en, "scheduler.invalidRangeValue", { part }) };
      }
      start = a;
      end = b;
    } else {
      const v = parseToken(rangePart, aliases);
      if (v === null) {
        return { error: tr(en, "scheduler.invalidValue", { part }) };
      }
      start = v;
      end = slashIdx >= 0 ? max : v;
    }

    if (start < min || end > upperBound || start > end) {
      return {
        error: tr(en, "scheduler.outOfRangeAllowed", { part, min, upperBound }),
      };
    }
    for (let cur = start; cur <= end; cur += step) {
      values.add(mapSevenToZero && cur === 7 ? 0 : cur);
    }
  }
  if (values.size === 0) {
    return { error: tr(en, "scheduler.fieldMatchedNothing", { field }) };
  }
  return { values };
}

interface ParsedCron {
  minutes: Set<number>;
  hours: Set<number>;
  doms: Set<number>;
  months: Set<number>;
  dows: Set<number>;
  domStar: boolean;
  dowStar: boolean;
  parts: [string, string, string, string, string];
}

function parseCronClient(
  expr: string,
  en: boolean,
): { parsed: ParsedCron } | { error: ParsedCronFieldError } {
  const expanded = expandCronMacro(expr);
  const parts = expanded.split(/\s+/).filter(Boolean);
  if (parts.length !== 5) {
    return {
      error: {
        fieldIndex: -1,
        message: tr(en, "scheduler.cronMustHave5Fields"),
      },
    };
  }

  const mRes = parseField(parts[0], 0, 59, false, undefined, en);
  if ("error" in mRes) return { error: { fieldIndex: 0, message: mRes.error } };
  const hRes = parseField(parts[1], 0, 23, false, undefined, en);
  if ("error" in hRes) return { error: { fieldIndex: 1, message: hRes.error } };
  const domRes = parseField(parts[2], 1, 31, false, undefined, en);
  if ("error" in domRes) return { error: { fieldIndex: 2, message: domRes.error } };
  const monRes = parseField(parts[3], 1, 12, false, MONTH_ALIASES, en);
  if ("error" in monRes) return { error: { fieldIndex: 3, message: monRes.error } };
  const dowRes = parseField(parts[4], 0, 6, true, DOW_ALIASES, en);
  if ("error" in dowRes) return { error: { fieldIndex: 4, message: dowRes.error } };

  return {
    parsed: {
      minutes: mRes.values,
      hours: hRes.values,
      doms: domRes.values,
      months: monRes.values,
      dows: dowRes.values,
      domStar: parts[2] === "*",
      dowStar: parts[4] === "*",
      parts: [parts[0], parts[1], parts[2], parts[3], parts[4]],
    },
  };
}

function matchesDate(cron: ParsedCron, d: Date): boolean {
  const month = d.getMonth() + 1;
  if (!cron.months.has(month)) return false;
  const dom = d.getDate();
  const dow = d.getDay();
  if (cron.domStar && cron.dowStar) return true;
  if (!cron.domStar && cron.dowStar) return cron.doms.has(dom);
  if (cron.domStar && !cron.dowStar) return cron.dows.has(dow);
  return cron.doms.has(dom) || cron.dows.has(dow);
}

function nextCronMatchAfter(cron: ParsedCron, afterUnixSecs: number): number | null {
  const startMs = (afterUnixSecs - (((afterUnixSecs % 60) + 60) % 60) + 60) * 1000;
  const cursor = new Date(startMs);
  const maxYear = cursor.getFullYear() + 8;

  // Fast scan first 180 minutes for near-term accuracy
  for (let i = 0; i < 180; i++) {
    const dt = new Date(startMs + i * 60_000);
    if (matchesDate(cron, dt) && cron.hours.has(dt.getHours()) && cron.minutes.has(dt.getMinutes())) {
      return Math.floor(dt.getTime() / 1000);
    }
  }

  // Calendar jump up to 8 years
  const cur = new Date(startMs + 180 * 60_000);
  cur.setSeconds(0, 0);
  for (let iter = 0; iter < 4096; iter++) {
    if (cur.getFullYear() > maxYear) return null;
    if (!cron.months.has(cur.getMonth() + 1)) {
      cur.setMonth(cur.getMonth() + 1, 1);
      cur.setHours(0, 0, 0, 0);
      continue;
    }
    if (!matchesDate(cron, cur)) {
      cur.setDate(cur.getDate() + 1);
      cur.setHours(0, 0, 0, 0);
      continue;
    }
    const startH = cur.getHours();
    const startM = cur.getMinutes();
    for (let h = startH; h < 24; h++) {
      if (!cron.hours.has(h)) continue;
      const mFrom = h === startH ? startM : 0;
      for (let m = mFrom; m < 60; m++) {
        if (cron.minutes.has(m)) {
          cur.setHours(h, m, 0, 0);
          const ts = Math.floor(cur.getTime() / 1000);
          if (ts > afterUnixSecs) return ts;
        }
      }
    }
    cur.setDate(cur.getDate() + 1);
    cur.setHours(0, 0, 0, 0);
  }
  return null;
}

export function previewScheduleLocal(
  kind: ScheduleKind,
  expr: string,
  count = 5,
  en = false,
  nowUnixSecs = Math.floor(Date.now() / 1000),
): LocalSchedulePreview {
  const timezone = getLocalTimezoneLabel();
  const n = Math.max(1, Math.min(20, count));
  const trimmed = expr.trim();

  if (kind === "once") {
    const ts = parseOnceTimestamp(trimmed);
    if (ts === null) {
      return {
        valid: false,
        error: tr(en, "scheduler.pickAValidDateAnd"),
        fieldError: null,
        normalizedExpr: null,
        timezone,
        nextRuns: [],
      };
    }
    if (ts <= nowUnixSecs) {
      return {
        valid: false,
        error: tr(en, "scheduler.oneShotTimeMustBe"),
        fieldError: null,
        normalizedExpr: formatLocalDateTimeInput(ts),
        timezone,
        nextRuns: [],
      };
    }
    return {
      valid: true,
      error: null,
      fieldError: null,
      normalizedExpr: formatLocalDateTimeInput(ts),
      timezone,
      nextRuns: [ts],
    };
  }

  if (kind === "interval") {
    if (!/^\d+$/.test(trimmed)) {
      return {
        valid: false,
        error: tr(en, "scheduler.intervalMustBeAPositive"),
        fieldError: null,
        normalizedExpr: null,
        timezone,
        nextRuns: [],
      };
    }
    const secs = Number.parseInt(trimmed, 10);
    if (secs < 60 || secs > 86_400 * 30) {
      return {
        valid: false,
        error: tr(en, "scheduler.intervalMustBeBetween1"),
        fieldError: null,
        normalizedExpr: null,
        timezone,
        nextRuns: [],
      };
    }
    const nextRuns: number[] = [];
    for (let i = 1; i <= n; i++) nextRuns.push(nowUnixSecs + secs * i);
    return { valid: true, error: null, fieldError: null, normalizedExpr: trimmed, timezone, nextRuns };
  }

  const parsed = parseCronClient(trimmed, en);
  if ("error" in parsed) {
    return {
      valid: false,
      error: parsed.error.message,
      fieldError: parsed.error,
      normalizedExpr: null,
      timezone,
      nextRuns: [],
    };
  }
  const nextRuns: number[] = [];
  let cursor = nowUnixSecs;
  for (let i = 0; i < n; i++) {
    const next = nextCronMatchAfter(parsed.parsed, cursor);
    if (next === null) break;
    nextRuns.push(next);
    cursor = next;
  }
  if (nextRuns.length === 0) {
    return {
      valid: false,
      error: tr(en, "scheduler.noExecutionTimeFoundWithin"),
      fieldError: { fieldIndex: 2, message: tr(en, "scheduler.impossibleCalendarDate") },
      normalizedExpr: null,
      timezone,
      nextRuns: [],
    };
  }
  return {
    valid: true,
    error: null,
    fieldError: null,
    normalizedExpr: parsed.parsed.parts.join(" "),
    timezone,
    nextRuns,
  };
}

export function splitIntervalSeconds(secs: number): { value: number; unit: IntervalUnit } {
  const safe = Number.isFinite(secs) && secs >= 60 ? secs : 1800;
  if (safe % 86400 === 0) return { value: safe / 86400, unit: "days" };
  if (safe % 3600 === 0) return { value: safe / 3600, unit: "hours" };
  return { value: Math.max(1, Math.round(safe / 60)), unit: "minutes" };
}

export function toIntervalSeconds(value: number, unit: IntervalUnit): number {
  const safe = Math.max(1, Math.floor(Number.isFinite(value) ? value : 1));
  if (unit === "days") return Math.min(30 * 86400, safe * 86400);
  if (unit === "hours") return Math.min(30 * 86400, safe * 3600);
  return Math.min(30 * 86400, safe * 60);
}

export function detectBuilderMode(
  kind: ScheduleKind,
  expr: string,
): {
  mode: ScheduleBuilderMode;
  intervalValue: number;
  intervalUnit: IntervalUnit;
  hour: number;
  minute: number;
  weekdays: number[];
  monthDays: number[];
} {
  const defaults = {
    intervalValue: 30,
    intervalUnit: "minutes" as IntervalUnit,
    hour: 9,
    minute: 0,
    weekdays: [1, 2, 3, 4, 5],
    monthDays: [1],
  };

  if (kind === "once") {
    return { ...defaults, mode: "once" };
  }

  if (kind === "interval") {
    const secs = Number.parseInt(expr.trim(), 10);
    const { value, unit } = splitIntervalSeconds(secs);
    return { ...defaults, mode: "interval", intervalValue: value, intervalUnit: unit };
  }

  const expanded = expandCronMacro(expr);
  const parts = expanded.split(/\s+/).filter(Boolean);
  if (parts.length !== 5) return { ...defaults, mode: "cron" };
  const [mPart, hPart, domPart, monPart, dowPart] = parts;

  if (/^\d+$/.test(mPart) && /^\d+$/.test(hPart) && monPart === "*") {
    const minute = Number.parseInt(mPart, 10);
    const hour = Number.parseInt(hPart, 10);
    if (minute >= 0 && minute <= 59 && hour >= 0 && hour <= 23) {
      if (domPart === "*" && dowPart === "*") {
        return { ...defaults, mode: "daily", hour, minute };
      }
      if (domPart === "*" && dowPart !== "*") {
        const res = parseField(dowPart, 0, 6, true, DOW_ALIASES, false);
        if ("values" in res && res.values.size > 0 && res.values.size < 7) {
          return {
            ...defaults,
            mode: "weekly",
            hour,
            minute,
            weekdays: Array.from(res.values).sort((a, b) => a - b),
          };
        }
      }
      if (domPart !== "*" && dowPart === "*") {
        const res = parseField(domPart, 1, 31, false, undefined, false);
        if ("values" in res && res.values.size > 0 && res.values.size <= 10) {
          return {
            ...defaults,
            mode: "monthly",
            hour,
            minute,
            monthDays: Array.from(res.values).sort((a, b) => a - b),
          };
        }
      }
    }
  }
  return { ...defaults, mode: "cron" };
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function formatWeekdays(days: number[], en: boolean): string {
  const sorted = Array.from(new Set(days)).sort((a, b) => a - b);
  const key = sorted.join(",");
  if (key === "1,2,3,4,5") return tr(en, "scheduler.weekdays2");
  if (key === "0,6") return tr(en, "scheduler.weekends2");
  if (sorted.length === 7) return tr(en, "scheduler.everyDay");
  const names = en ? DOW_EN : DOW_ZH;
  // Move Sunday (0) to end in Chinese display for natural Mon..Sun order
  const ordered = en ? sorted : [...sorted.filter((d) => d !== 0), ...(sorted.includes(0) ? [0] : [])];
  return tr(en, "scheduler.every") + ordered.map((d) => names[d]).join(tr(en, "common.text"));
}

export function describeSchedule(kind: ScheduleKind, expr: string, en: boolean): string {
  const trimmed = expr.trim();
  if (!trimmed) return tr(en, "scheduler.notConfigured");

  if (kind === "once") {
    const ts = parseOnceTimestamp(trimmed);
    if (ts === null) return tr(en, "scheduler.invalidOneShotDatetime");
    const localStr = formatLocalDateTimeInput(ts).replace("T", " ");
    return tr(en, "scheduler.oneShot", { localStr });
  }

  if (kind === "interval") {
    const secs = Number.parseInt(trimmed, 10);
    if (!Number.isFinite(secs) || secs < 60) {
      return tr(en, "scheduler.everyS", { trimmed });
    }
    const { value, unit } = splitIntervalSeconds(secs);
    if (unit === "days") {
      return en
        ? value === 1
          ? "Every day"
          : `Every ${value} days`
        : value === 1
          ? "每 1 天"
          : `每 ${value} 天`;
    }
    if (unit === "hours") {
      return en
        ? value === 1
          ? "Every hour"
          : `Every ${value} hours`
        : value === 1
          ? "每小时"
          : `每 ${value} 小时`;
    }
    return en ? (value === 1 ? "Every minute" : `Every ${value} min`) : `每 ${value} 分钟`;
  }

  const expanded = expandCronMacro(trimmed);
  const parsed = parseCronClient(expanded, en);
  if ("error" in parsed) {
    return tr(en, "scheduler.invalidCronExpression");
  }

  const [mPart, hPart, domPart, monPart, dowPart] = parsed.parsed.parts;

  // Every N minutes: */N * * * *
  if (/^\*\/(\d+)$/.test(mPart) && hPart === "*" && domPart === "*" && monPart === "*" && dowPart === "*") {
    const n = mPart.slice(2);
    return tr(en, "scheduler.everyMinutes", { n });
  }
  // Hourly at minute M: M * * * *
  if (/^\d+$/.test(mPart) && hPart === "*" && domPart === "*" && monPart === "*" && dowPart === "*") {
    const m = Number.parseInt(mPart, 10);
    return en ? `Hourly at :${pad2(m)}` : m === 0 ? "每小时整点执行" : `每小时第 ${m} 分执行`;
  }
  // Every N hours: M */N * * *
  if (
    /^\d+$/.test(mPart) &&
    /^\*\/(\d+)$/.test(hPart) &&
    domPart === "*" &&
    monPart === "*" &&
    dowPart === "*"
  ) {
    const m = Number.parseInt(mPart, 10);
    const n = hPart.slice(2);
    return tr(en, "scheduler.everyHAt", { n, value: pad2(m) });
  }

  // Exact hour(s) & minute(s)
  const mins = Array.from(parsed.parsed.minutes).sort((a, b) => a - b);
  const hours = Array.from(parsed.parsed.hours).sort((a, b) => a - b);
  const timeStr =
    mins.length === 1 && hours.length <= 4
      ? hours.map((h) => `${pad2(h)}:${pad2(mins[0])}`).join(" / ")
      : hours.length === 1 && mins.length <= 4
        ? mins.map((m) => `${pad2(hours[0])}:${pad2(m)}`).join(" / ")
        : null;

  if (timeStr && monPart === "*") {
    if (domPart === "*" && dowPart === "*") {
      return tr(en, "scheduler.dailyAt", { timeStr });
    }
    if (domPart === "*" && dowPart !== "*") {
      const wLabel = formatWeekdays(Array.from(parsed.parsed.dows), en);
      return tr(en, "scheduler.at", { wLabel, timeStr });
    }
    if (domPart !== "*" && dowPart === "*") {
      const doms = Array.from(parsed.parsed.doms).sort((a, b) => a - b);
      const dLabel =
        doms.length <= 5
          ? doms.map((d) => tr(en, "scheduler.text", { d })).join(tr(en, "common.text"))
          : domPart;
      return tr(en, "scheduler.monthlyOnDayAt", { dLabel, timeStr });
    }
  }

  return tr(en, "scheduler.cron", { expanded });
}

export function formatRelativeCountdown(
  targetUnixSecs: number | null | undefined,
  en: boolean,
  nowUnixSecs = Math.floor(Date.now() / 1000),
): string {
  if (!targetUnixSecs) return tr(en, "scheduler.paused2");
  const diff = targetUnixSecs - nowUnixSecs;
  if (diff <= 0) return tr(en, "scheduler.dueNow");
  if (diff < 60) return tr(en, "scheduler.inS", { diff });
  const mins = Math.floor(diff / 60);
  if (mins < 60) return tr(en, "scheduler.inM", { mins });
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hours < 24) {
    return en
      ? remMins > 0
        ? `in ${hours}h ${remMins}m`
        : `in ${hours}h`
      : remMins > 0
        ? `${hours} 小时 ${remMins} 分后`
        : `${hours} 小时后`;
  }
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return en
    ? remHours > 0
      ? `in ${days}d ${remHours}h`
      : `in ${days}d`
    : remHours > 0
      ? `${days} 天 ${remHours} 小时后`
      : `${days} 天后`;
}

export function formatPreviewTimestamp(
  ts: number,
  en: boolean,
  nowMs = Date.now(),
): { dateLabel: string; timeLabel: string; relative: string } {
  const dt = new Date(ts * 1000);
  const now = new Date(nowMs);
  const todayKey = `${now.getFullYear()}-${now.getMonth()}-${now.getDate()}`;
  const tomorrow = new Date(nowMs + 86_400_000);
  const tomorrowKey = `${tomorrow.getFullYear()}-${tomorrow.getMonth()}-${tomorrow.getDate()}`;
  const dtKey = `${dt.getFullYear()}-${dt.getMonth()}-${dt.getDate()}`;

  const dowName = (en ? DOW_EN : DOW_ZH)[dt.getDay()];
  const mmdd = `${pad2(dt.getMonth() + 1)}-${pad2(dt.getDate())}`;
  let dateLabel: string;
  if (dtKey === todayKey) {
    dateLabel = tr(en, "scheduler.today", { dowName });
  } else if (dtKey === tomorrowKey) {
    dateLabel = tr(en, "scheduler.tomorrow", { dowName });
  } else {
    dateLabel = `${mmdd} · ${dowName}`;
  }
  const timeLabel = `${pad2(dt.getHours())}:${pad2(dt.getMinutes())}`;
  const relative = formatRelativeCountdown(ts, en, Math.floor(nowMs / 1000));
  return { dateLabel, timeLabel, relative };
}

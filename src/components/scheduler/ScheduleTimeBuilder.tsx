import { tr } from "../../lib/i18n";
import { useEffect, useState } from "react";
import { Calendar, CalendarCheck2, CalendarDays, Check, Clock, Code2, Repeat } from "lucide-react";
import { Select } from "../Select";
import type { ScheduleKind } from "../../lib/ipc";
import {
  describeSchedule,
  detectBuilderMode,
  expandCronMacro,
  formatLocalDateTimeInput,
  parseOnceTimestamp,
  toIntervalSeconds,
  type IntervalUnit,
  type ParsedCronFieldError,
  type ScheduleBuilderMode,
} from "../../lib/cronSchedule";

interface Props {
  scheduleKind: ScheduleKind;
  scheduleExpr: string;
  en: boolean;
  fieldError: ParsedCronFieldError | null;
  errorText: string | null;
  onChange: (kind: ScheduleKind, expr: string) => void;
}

const INTERVAL_PRESETS: { labelZh: string; labelEn: string; value: number; unit: IntervalUnit }[] = [
  { labelZh: "5 分钟", labelEn: "5m", value: 5, unit: "minutes" },
  { labelZh: "15 分钟", labelEn: "15m", value: 15, unit: "minutes" },
  { labelZh: "30 分钟", labelEn: "30m", value: 30, unit: "minutes" },
  { labelZh: "1 小时", labelEn: "1h", value: 1, unit: "hours" },
  { labelZh: "6 小时", labelEn: "6h", value: 6, unit: "hours" },
  { labelZh: "1 天", labelEn: "1d", value: 1, unit: "days" },
];

const DAILY_TIMES = [
  { labelZh: "早高峰 08:30", labelEn: "08:30", h: 8, m: 30 },
  { labelZh: "上班 09:30", labelEn: "09:30", h: 9, m: 30 },
  { labelZh: "午间 12:00", labelEn: "12:00", h: 12, m: 0 },
  { labelZh: "晚间 20:00", labelEn: "20:00", h: 20, m: 0 },
  { labelZh: "凌晨 02:00", labelEn: "02:00", h: 2, m: 0 },
];

const CRON_RECIPES = [
  { labelZh: "每 15 分钟", labelEn: "Every 15m", expr: "*/15 * * * *" },
  { labelZh: "每 2 小时", labelEn: "Every 2h", expr: "0 */2 * * *" },
  { labelZh: "每天 08:00", labelEn: "Daily 08:00", expr: "0 8 * * *" },
  { labelZh: "工作日 09:30", labelEn: "Weekdays 09:30", expr: "30 9 * * 1-5" },
  { labelZh: "每周一 09:00", labelEn: "Mon 09:00", expr: "0 9 * * 1" },
  { labelZh: "每月 1 日 03:00", labelEn: "Monthly 1st 03:00", expr: "0 3 1 * *" },
];

const WEEKDAY_BUTTONS = [
  { dow: 1, zh: "一", en: "Mon" },
  { dow: 2, zh: "二", en: "Tue" },
  { dow: 3, zh: "三", en: "Wed" },
  { dow: 4, zh: "四", en: "Thu" },
  { dow: 5, zh: "五", en: "Fri" },
  { dow: 6, zh: "六", en: "Sat" },
  { dow: 0, zh: "日", en: "Sun" },
];

const QUICK_MONTH_DAYS = [1, 5, 10, 15, 20, 25, 28];

const CRON_FIELD_META = [
  { idx: 0, zh: "分", en: "Min", range: "0–59", hintZh: "如 */15 或 30", hintEn: "e.g. */15 or 30" },
  { idx: 1, zh: "时", en: "Hour", range: "0–23", hintZh: "如 9 或 9,18", hintEn: "e.g. 9 or 9,18" },
  { idx: 2, zh: "日", en: "Day", range: "1–31", hintZh: "如 * 或 1,15", hintEn: "e.g. * or 1,15" },
  { idx: 3, zh: "月", en: "Mon", range: "1–12", hintZh: "如 * 或 JAN-JUN", hintEn: "e.g. * or JAN-JUN" },
  { idx: 4, zh: "周", en: "Dow", range: "0–6", hintZh: "如 1-5 / MON-FRI", hintEn: "e.g. 1-5 / MON-FRI" },
];

const HOURS = Array.from({ length: 24 }, (_, i) => ({
  value: String(i),
  label: `${String(i).padStart(2, "0")}`,
}));

const MINUTES = Array.from({ length: 60 }, (_, i) => ({
  value: String(i),
  label: `${String(i).padStart(2, "0")}`,
}));

function formatDaysCron(days: number[]): string {
  const sorted = Array.from(new Set(days)).sort((a, b) => a - b);
  if (sorted.length === 0) return "1";
  if (sorted.join(",") === "1,2,3,4,5") return "1-5";
  return sorted.join(",");
}

export function ScheduleTimeBuilder({
  scheduleKind,
  scheduleExpr,
  en,
  fieldError,
  errorText,
  onChange,
}: Props) {
  const initialDetected = detectBuilderMode(scheduleKind, scheduleExpr);
  const [mode, setMode] = useState<ScheduleBuilderMode>(initialDetected.mode);
  const [intervalVal, setIntervalVal] = useState(String(initialDetected.intervalValue));
  const [intervalUnit, setIntervalUnit] = useState<IntervalUnit>(initialDetected.intervalUnit);
  const [hour, setHour] = useState(initialDetected.hour);
  const [minute, setMinute] = useState(initialDetected.minute);
  const [weekdays, setWeekdays] = useState<number[]>(initialDetected.weekdays);
  const [monthDays, setMonthDays] = useState<number[]>(initialDetected.monthDays);
  const [activeCronField, setActiveCronField] = useState<number | null>(null);

  // Sync visual controls if parent externally replaces schedule (e.g. template apply)
  useEffect(() => {
    const detected = detectBuilderMode(scheduleKind, scheduleExpr);
    if (mode !== "cron") {
      setIntervalVal(String(detected.intervalValue));
      setIntervalUnit(detected.intervalUnit);
      setHour(detected.hour);
      setMinute(detected.minute);
      setWeekdays(detected.weekdays);
      setMonthDays(detected.monthDays);
    }
  }, [scheduleKind, scheduleExpr]);

  const emitInterval = (valRaw: string, unit: IntervalUnit) => {
    const parsed = Number.parseInt(valRaw, 10);
    const clamped = Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
    const secs = toIntervalSeconds(clamped, unit);
    onChange("interval", String(secs));
  };

  const emitDaily = (h: number, m: number) => {
    onChange("cron", `${m} ${h} * * *`);
  };

  const emitWeekly = (h: number, m: number, dows: number[]) => {
    const next = dows.length > 0 ? dows : [1];
    onChange("cron", `${m} ${h} * * ${formatDaysCron(next)}`);
  };

  const emitMonthly = (h: number, m: number, doms: number[]) => {
    const next = doms.length > 0 ? doms : [1];
    onChange("cron", `${m} ${h} ${formatDaysCron(next)} * *`);
  };

  const defaultOnceExpr = () => {
    const dt = new Date(Date.now() + 3600_000);
    dt.setSeconds(0, 0);
    return formatLocalDateTimeInput(Math.floor(dt.getTime() / 1000));
  };

  const onceValue =
    scheduleKind === "once"
      ? (() => {
          const ts = parseOnceTimestamp(scheduleExpr);
          return ts ? formatLocalDateTimeInput(ts) : scheduleExpr;
        })()
      : defaultOnceExpr();

  const applyOnceOffset = (offsetSecs: number) => {
    const target = Math.floor(Date.now() / 1000) + offsetSecs;
    onChange("once", formatLocalDateTimeInput(target));
  };

  const applyOnceTodayOrTomorrow = (h: number, m: number) => {
    const dt = new Date();
    dt.setHours(h, m, 0, 0);
    if (dt.getTime() <= Date.now() + 60_000) {
      dt.setDate(dt.getDate() + 1);
    }
    onChange("once", formatLocalDateTimeInput(Math.floor(dt.getTime() / 1000)));
  };

  const switchMode = (next: ScheduleBuilderMode) => {
    setMode(next);
    if (next === "interval") {
      emitInterval(intervalVal || "30", intervalUnit);
    } else if (next === "daily") {
      emitDaily(hour, minute);
    } else if (next === "weekly") {
      emitWeekly(hour, minute, weekdays);
    } else if (next === "monthly") {
      emitMonthly(hour, minute, monthDays);
    } else if (next === "once") {
      onChange("once", scheduleKind === "once" && scheduleExpr.trim() ? scheduleExpr : defaultOnceExpr());
    } else {
      if (scheduleKind !== "cron") {
        onChange("cron", `${minute} ${hour} * * 1-5`);
      }
    }
  };

  const expandedCron = scheduleKind === "cron" ? expandCronMacro(scheduleExpr) : "";
  const cronTokens = expandedCron.split(/\s+/).filter(Boolean);

  const updateCronSegment = (idx: number, val: string) => {
    const base = cronTokens.length === 5 ? [...cronTokens] : ["0", "9", "*", "*", "*"];
    base[idx] = val.trim() || "*";
    onChange("cron", base.join(" "));
  };

  const modes: { id: ScheduleBuilderMode; zh: string; en: string; icon: typeof Repeat }[] = [
    { id: "interval", zh: "按间隔", en: "Interval", icon: Repeat },
    { id: "daily", zh: "每天", en: "Daily", icon: Clock },
    { id: "weekly", zh: "每周", en: "Weekly", icon: CalendarDays },
    { id: "monthly", zh: "每月", en: "Monthly", icon: Calendar },
    { id: "once", zh: "单次定时", en: "One-Shot", icon: CalendarCheck2 },
    { id: "cron", zh: "Cron", en: "Cron", icon: Code2 },
  ];

  const timePickerRow = (onTimeChange: (h: number, m: number) => void) => (
    <div className="flex flex-wrap items-center gap-2.5">
      <span className="text-[11px] font-medium text-neutral-300">{tr(en, "scheduler.executionTime")}</span>
      <div className="flex items-center gap-1.5">
        <div className="w-[74px]">
          <Select
            aria-label={tr(en, "scheduler.hour")}
            className="w-full"
            value={String(hour)}
            onValueChange={(v) => {
              const h = Number.parseInt(v, 10);
              setHour(h);
              onTimeChange(h, minute);
            }}
            options={HOURS}
          />
        </div>
        <span className="font-mono text-sm font-semibold text-weak">:</span>
        <div className="w-[74px]">
          <Select
            aria-label={tr(en, "scheduler.minute")}
            className="w-full"
            value={String(minute)}
            onValueChange={(v) => {
              const m = Number.parseInt(v, 10);
              setMinute(m);
              onTimeChange(hour, m);
            }}
            options={MINUTES}
          />
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-1">
        {DAILY_TIMES.map((p) => {
          const active = hour === p.h && minute === p.m;
          return (
            <button
              key={`${p.h}:${p.m}`}
              type="button"
              onClick={() => {
                setHour(p.h);
                setMinute(p.m);
                onTimeChange(p.h, p.m);
              }}
              className={`rounded-md border px-2 py-0.5 text-[10.5px] transition-colors ${
                active
                  ? "border-white/[0.22] bg-raised font-medium text-neutral-100"
                  : "border-edge bg-bg text-weak hover:border-white/[0.16] hover:text-neutral-200"
              }`}
            >
              {en ? p.labelEn : p.labelZh}
            </button>
          );
        })}
      </div>
    </div>
  );

  return (
    <div className="space-y-2.5">
      {/* 6-mode segmented control */}
      <div
        role="tablist"
        aria-label={tr(en, "scheduler.scheduleMode")}
        className="grid grid-cols-3 gap-0.5 rounded-lg border border-edge bg-bg p-0.5 sm:grid-cols-6"
      >
        {modes.map((m) => {
          const Icon = m.icon;
          const active = mode === m.id;
          return (
            <button
              key={m.id}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => switchMode(m.id)}
              className={`inline-flex items-center justify-center gap-1 rounded-md px-0.5 lg:px-1.5 py-1 text-[11px] transition-colors ${
                active
                  ? "bg-raised font-medium text-neutral-100"
                  : "text-weak hover:bg-white/[0.04] hover:text-neutral-200"
              }`}
            >
              <Icon
                size={12}
                aria-hidden="true"
                className={`hidden lg:block ${active ? "text-neutral-100" : "opacity-75"}`}
              />
              <span className="truncate">{en ? m.en : m.zh}</span>
            </button>
          );
        })}
      </div>

      {/* Mode Content Card */}
      <div className="rounded-lg border border-edge bg-panel p-3">
        {mode === "interval" && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center gap-2.5">
              <span className="text-[11px] font-medium text-neutral-300">{tr(en, "scheduler.runEvery")}</span>
              <input
                id="sched-interval-value"
                aria-label={tr(en, "scheduler.intervalValue")}
                type="number"
                min={1}
                max={intervalUnit === "days" ? 30 : intervalUnit === "hours" ? 720 : 43200}
                value={intervalVal}
                onChange={(e) => {
                  setIntervalVal(e.target.value);
                  emitInterval(e.target.value, intervalUnit);
                }}
                className="conch-input-glass h-8 w-24 rounded-md px-2.5 text-center font-mono text-xs font-semibold text-neutral-100"
              />
              <div className="w-28">
                <Select
                  aria-label={tr(en, "scheduler.intervalUnit")}
                  className="w-full"
                  value={intervalUnit}
                  onValueChange={(v) => {
                    const u = v as IntervalUnit;
                    setIntervalUnit(u);
                    emitInterval(intervalVal || "1", u);
                  }}
                  options={[
                    { value: "minutes", label: tr(en, "scheduler.minutes") },
                    { value: "hours", label: tr(en, "scheduler.hours") },
                    { value: "days", label: tr(en, "scheduler.days") },
                  ]}
                />
              </div>
              <span className="text-[11px] text-weak">{tr(en, "scheduler.automatically")}</span>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-[10.5px] text-weak">{tr(en, "scheduler.quick")}</span>
              {INTERVAL_PRESETS.map((p) => {
                const secs = String(toIntervalSeconds(p.value, p.unit));
                const active = scheduleKind === "interval" && scheduleExpr.trim() === secs;
                return (
                  <button
                    key={secs}
                    type="button"
                    onClick={() => {
                      setIntervalVal(String(p.value));
                      setIntervalUnit(p.unit);
                      onChange("interval", secs);
                    }}
                    className={`rounded-md border px-2 py-0.5 text-[10.5px] transition-colors ${
                      active
                        ? "border-white/[0.22] bg-raised font-medium text-neutral-100"
                        : "border-edge bg-bg text-weak hover:border-white/[0.16] hover:text-neutral-200"
                    }`}
                  >
                    {en ? p.labelEn : p.labelZh}
                  </button>
                );
              })}
            </div>
          </div>
        )}

        {mode === "daily" && <div className="space-y-2.5">{timePickerRow(emitDaily)}</div>}

        {mode === "weekly" && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-1.5">
                {WEEKDAY_BUTTONS.map((w) => {
                  const active = weekdays.includes(w.dow);
                  return (
                    <button
                      key={w.dow}
                      type="button"
                      aria-pressed={active}
                      onClick={() => {
                        const next = active
                          ? weekdays.length > 1
                            ? weekdays.filter((d) => d !== w.dow)
                            : weekdays
                          : [...weekdays, w.dow].sort((a, b) => a - b);
                        setWeekdays(next);
                        emitWeekly(hour, minute, next);
                      }}
                      className={`h-7 min-w-[34px] rounded-md border px-2 text-[11px] font-medium transition-colors ${
                        active
                          ? "border-white/[0.22] bg-raised text-neutral-100"
                          : "border-edge bg-bg text-weak hover:border-white/[0.16] hover:text-neutral-200"
                      }`}
                    >
                      {en ? w.en : w.zh}
                    </button>
                  );
                })}
              </div>
              <div className="flex items-center gap-1 text-[10.5px]">
                <button
                  type="button"
                  onClick={() => {
                    const next = [1, 2, 3, 4, 5];
                    setWeekdays(next);
                    emitWeekly(hour, minute, next);
                  }}
                  className="rounded-md px-2 py-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
                >
                  {tr(en, "scheduler.weekdays")}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    const next = [0, 6];
                    setWeekdays(next);
                    emitWeekly(hour, minute, next);
                  }}
                  className="rounded-md px-2 py-1 text-weak transition-colors hover:bg-raised hover:text-neutral-100"
                >
                  {tr(en, "scheduler.weekends")}
                </button>
              </div>
            </div>
            {timePickerRow((h, m) => emitWeekly(h, m, weekdays))}
          </div>
        )}

        {mode === "monthly" && (
          <div className="space-y-3">
            <div className="space-y-1.5">
              <div className="flex items-center justify-between">
                <span className="text-[11px] font-medium text-neutral-300">
                  {tr(en, "scheduler.daySOfMonth1")}
                </span>
                <span className="font-mono text-[10.5px] text-neutral-200">
                  {monthDays.map((d) => tr(en, "scheduler.text", { d })).join(" · ")}
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-1.5">
                {QUICK_MONTH_DAYS.map((d) => {
                  const active = monthDays.includes(d);
                  return (
                    <button
                      key={d}
                      type="button"
                      aria-pressed={active}
                      onClick={() => {
                        const next = active
                          ? monthDays.length > 1
                            ? monthDays.filter((x) => x !== d)
                            : monthDays
                          : [...monthDays, d].sort((a, b) => a - b);
                        setMonthDays(next);
                        emitMonthly(hour, minute, next);
                      }}
                      className={`h-7 min-w-[38px] rounded-md border px-2 font-mono text-[11px] transition-colors ${
                        active
                          ? "border-white/[0.22] bg-raised font-medium text-neutral-100"
                          : "border-edge bg-bg text-weak hover:border-white/[0.16] hover:text-neutral-200"
                      }`}
                    >
                      {en ? d : `${d}日`}
                    </button>
                  );
                })}
                <div className="ml-1 flex items-center gap-1">
                  <span className="text-[10.5px] text-weak">{tr(en, "scheduler.other")}</span>
                  <input
                    aria-label={tr(en, "scheduler.customDayOfMonth")}
                    type="number"
                    min={1}
                    max={31}
                    placeholder="1-31"
                    className="conch-input-glass h-7 w-16 rounded-md px-2 text-center font-mono text-[11px] text-neutral-100"
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        const v = Number.parseInt(e.currentTarget.value, 10);
                        if (v >= 1 && v <= 31 && !monthDays.includes(v)) {
                          const next = [...monthDays, v].sort((a, b) => a - b);
                          setMonthDays(next);
                          emitMonthly(hour, minute, next);
                          e.currentTarget.value = "";
                        }
                      }
                    }}
                    onBlur={(e) => {
                      const v = Number.parseInt(e.currentTarget.value, 10);
                      if (v >= 1 && v <= 31 && !monthDays.includes(v)) {
                        const next = [...monthDays, v].sort((a, b) => a - b);
                        setMonthDays(next);
                        emitMonthly(hour, minute, next);
                        e.currentTarget.value = "";
                      }
                    }}
                  />
                </div>
              </div>
            </div>
            {timePickerRow((h, m) => emitMonthly(h, m, monthDays))}
          </div>
        )}

        {mode === "once" && (
          <div className="space-y-3">
            <div className="flex flex-wrap items-center gap-2.5">
              <label htmlFor="sched-once-datetime" className="text-[11px] font-medium text-neutral-300">
                {tr(en, "scheduler.runOnceAt")}
              </label>
              <input
                id="sched-once-datetime"
                aria-label={tr(en, "scheduler.oneShotDateAndTime")}
                type="datetime-local"
                value={onceValue}
                onChange={(e) => onChange("once", e.target.value)}
                className="conch-input-glass h-8 rounded-md px-2.5 font-mono text-xs text-neutral-100 [color-scheme:dark]"
              />
              <span className="rounded bg-raised px-2 py-0.5 text-[10px] text-neutral-300">
                {tr(en, "scheduler.autoDisablesAfterExecution")}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-[10.5px] text-weak">{tr(en, "scheduler.quick2")}</span>
              <button
                type="button"
                onClick={() => applyOnceOffset(900)}
                className="rounded-md border border-edge bg-bg px-2 py-0.5 text-[10.5px] text-weak transition-colors hover:border-white/[0.18] hover:text-neutral-100"
              >
                {tr(en, "scheduler.in15Min")}
              </button>
              <button
                type="button"
                onClick={() => applyOnceOffset(3600)}
                className="rounded-md border border-edge bg-bg px-2 py-0.5 text-[10.5px] text-weak transition-colors hover:border-white/[0.18] hover:text-neutral-100"
              >
                {tr(en, "scheduler.in1Hour")}
              </button>
              <button
                type="button"
                onClick={() => applyOnceTodayOrTomorrow(23, 0)}
                className="rounded-md border border-edge bg-bg px-2 py-0.5 text-[10.5px] text-weak transition-colors hover:border-white/[0.18] hover:text-neutral-100"
              >
                {tr(en, "scheduler.tonight2300")}
              </button>
              <button
                type="button"
                onClick={() => applyOnceTodayOrTomorrow(8, 0)}
                className="rounded-md border border-edge bg-bg px-2 py-0.5 text-[10.5px] text-weak transition-colors hover:border-white/[0.18] hover:text-neutral-100"
              >
                {tr(en, "scheduler.next0800")}
              </button>
            </div>
            {errorText && <p className="text-[11px] text-danger">{errorText}</p>}
          </div>
        )}

        {mode === "cron" && (
          <div className="space-y-3">
            {/* Full expression input + live semantic badge */}
            <div className="space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <label htmlFor="sched-expr-input" className="text-[11px] font-medium text-neutral-300">
                  {tr(en, "scheduler.n5FieldCronExpressionOr")}
                </label>
                <span
                  className={`inline-flex items-center gap-1 rounded px-2 py-0.5 text-[10px] font-medium ${
                    errorText ? "bg-danger/15 text-danger" : "bg-ok/15 text-ok"
                  }`}
                >
                  {errorText ? (
                    <Clock size={10} aria-hidden="true" />
                  ) : (
                    <Check size={10} aria-hidden="true" />
                  )}
                  {errorText ? tr(en, "scheduler.invalidSyntax") : describeSchedule("cron", scheduleExpr, en)}
                </span>
              </div>
              <input
                id="sched-expr-input"
                aria-label={tr(en, "scheduler.cronExpression")}
                value={scheduleExpr}
                onChange={(e) => onChange("cron", e.target.value)}
                placeholder="30 9 * * 1-5"
                className={`conch-input-glass h-8 w-full rounded-md px-2.5 font-mono text-xs tracking-wider text-neutral-100 ${
                  errorText ? "!border-danger/55" : ""
                }`}
              />
            </div>

            {/* 5 interactive segment boxes */}
            <div className="grid grid-cols-5 gap-1.5">
              {CRON_FIELD_META.map((meta) => {
                const token = cronTokens[meta.idx] ?? "*";
                const isErr = fieldError?.fieldIndex === meta.idx;
                const isActive = activeCronField === meta.idx;
                return (
                  <div
                    key={meta.idx}
                    className={`rounded-md border px-2 py-1.5 transition-colors ${
                      isErr
                        ? "border-danger/55 bg-danger/10"
                        : isActive
                          ? "border-white/[0.24] bg-raised/70"
                          : "border-edge bg-bg"
                    }`}
                  >
                    <div className="flex items-center justify-between text-[10px]">
                      <span className={isErr ? "font-medium text-danger" : "font-medium text-neutral-300"}>
                        {en ? meta.en : meta.zh}
                      </span>
                      <span className="font-mono text-[9.5px] text-weak">{meta.range}</span>
                    </div>
                    <input
                      aria-label={en ? `Cron ${meta.en}` : `Cron ${meta.zh}`}
                      value={token}
                      onFocus={() => setActiveCronField(meta.idx)}
                      onBlur={() => setActiveCronField(null)}
                      onChange={(e) => updateCronSegment(meta.idx, e.target.value)}
                      className="mt-1 w-full bg-transparent font-mono text-xs font-semibold text-neutral-100 outline-none"
                    />
                  </div>
                );
              })}
            </div>

            {/* Field hint or exact syntax error */}
            {errorText ? (
              <p className="text-[11px] text-danger">{errorText}</p>
            ) : activeCronField !== null ? (
              <p className="text-[10.5px] text-neutral-300">
                {en
                  ? `${CRON_FIELD_META[activeCronField].en} (${CRON_FIELD_META[activeCronField].range}): ${CRON_FIELD_META[activeCronField].hintEn} · * any · / step · - range · , list`
                  : `${CRON_FIELD_META[activeCronField].zh}（${CRON_FIELD_META[activeCronField].range}）：${CRON_FIELD_META[activeCronField].hintZh} · 支持 * 任意、/ 步长、- 范围、, 多选`}
              </p>
            ) : (
              <div className="flex flex-wrap items-center gap-1">
                <span className="text-[10.5px] text-weak">{tr(en, "scheduler.templates")}</span>
                {CRON_RECIPES.map((r) => {
                  const active = expandedCron === r.expr;
                  return (
                    <button
                      key={r.expr}
                      type="button"
                      onClick={() => onChange("cron", r.expr)}
                      className={`rounded-md border px-2 py-0.5 text-[10.5px] transition-colors ${
                        active
                          ? "border-white/[0.22] bg-raised font-medium text-neutral-100"
                          : "border-edge bg-bg text-weak hover:border-white/[0.16] hover:text-neutral-200"
                      }`}
                    >
                      {en ? r.labelEn : r.labelZh}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

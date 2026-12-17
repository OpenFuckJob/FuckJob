import { DatePicker } from "antd";
import { parseInterviewDateTime } from "../../lib/ics";

/* ── Native Date adapter for AntD DatePicker (avoids direct dayjs dependency) ── */

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function addMonthsSafe(date: Date, diff: number): Date {
  const totalMonths = date.getFullYear() * 12 + date.getMonth() + diff;
  const year = Math.floor(totalMonths / 12);
  const month = ((totalMonths % 12) + 12) % 12;
  const maxDay = new Date(year, month + 1, 0).getDate();
  return new Date(
    year,
    month,
    Math.min(date.getDate(), maxDay),
    date.getHours(),
    date.getMinutes(),
    date.getSeconds(),
    date.getMilliseconds(),
  );
}

function formatNativeDate(date: Date, fmt: string): string {
  if (!(date instanceof Date) || Number.isNaN(date.getTime())) return "";
  return fmt.replace(/YYYY|MM|M|DD|D|HH|H|mm|m|ss|s/g, (token) => {
    switch (token) {
      case "YYYY":
        return String(date.getFullYear());
      case "MM":
        return pad2(date.getMonth() + 1);
      case "M":
        return String(date.getMonth() + 1);
      case "DD":
        return pad2(date.getDate());
      case "D":
        return String(date.getDate());
      case "HH":
        return pad2(date.getHours());
      case "H":
        return String(date.getHours());
      case "mm":
        return pad2(date.getMinutes());
      case "m":
        return String(date.getMinutes());
      case "ss":
        return pad2(date.getSeconds());
      case "s":
        return String(date.getSeconds());
      default:
        return token;
    }
  });
}

function parseNativeDate(text: string): Date | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  const parsed = parseInterviewDateTime(trimmed);
  if (parsed && !parsed.note) return parsed.date;
  const dateOnly = /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})$/.exec(trimmed);
  if (dateOnly) {
    const y = Number(dateOnly[1]);
    const m = Number(dateOnly[2]);
    const d = Number(dateOnly[3]);
    const result = new Date(y, m - 1, d, 0, 0, 0, 0);
    if (
      !Number.isNaN(result.getTime()) &&
      result.getFullYear() === y &&
      result.getMonth() === m - 1 &&
      result.getDate() === d
    ) {
      return result;
    }
  }
  return null;
}

const nativeDateGenerateConfig = {
  getNow: () => new Date(),
  getFixedDate: (fixed: string) => {
    const match = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(fixed.trim());
    if (match) {
      return new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
    }
    return new Date(fixed);
  },
  getEndDate: (value: Date) =>
    new Date(value.getFullYear(), value.getMonth() + 1, 0, 23, 59, 59, 999),
  getWeekDay: (value: Date) => value.getDay(),
  getYear: (value: Date) => value.getFullYear(),
  getMonth: (value: Date) => value.getMonth(),
  getDate: (value: Date) => value.getDate(),
  getHour: (value: Date) => value.getHours(),
  getMinute: (value: Date) => value.getMinutes(),
  getSecond: (value: Date) => value.getSeconds(),
  getMillisecond: (value: Date) => value.getMilliseconds(),
  addYear: (value: Date, diff: number) => addMonthsSafe(value, diff * 12),
  addMonth: (value: Date, diff: number) => addMonthsSafe(value, diff),
  addDate: (value: Date, diff: number) => {
    const next = new Date(value.getTime());
    next.setDate(next.getDate() + diff);
    return next;
  },
  setYear: (value: Date, year: number) => {
    const maxDay = new Date(year, value.getMonth() + 1, 0).getDate();
    return new Date(
      year,
      value.getMonth(),
      Math.min(value.getDate(), maxDay),
      value.getHours(),
      value.getMinutes(),
      value.getSeconds(),
      value.getMilliseconds(),
    );
  },
  setMonth: (value: Date, month: number) => {
    const maxDay = new Date(value.getFullYear(), month + 1, 0).getDate();
    return new Date(
      value.getFullYear(),
      month,
      Math.min(value.getDate(), maxDay),
      value.getHours(),
      value.getMinutes(),
      value.getSeconds(),
      value.getMilliseconds(),
    );
  },
  setDate: (value: Date, num: number) => {
    const next = new Date(value.getTime());
    next.setDate(num);
    return next;
  },
  setHour: (value: Date, hour: number) => {
    const next = new Date(value.getTime());
    next.setHours(hour);
    return next;
  },
  setMinute: (value: Date, minute: number) => {
    const next = new Date(value.getTime());
    next.setMinutes(minute);
    return next;
  },
  setSecond: (value: Date, second: number) => {
    const next = new Date(value.getTime());
    next.setSeconds(second);
    return next;
  },
  setMillisecond: (value: Date, ms: number) => {
    const next = new Date(value.getTime());
    next.setMilliseconds(ms);
    return next;
  },
  isAfter: (date1: Date, date2: Date) => date1.getTime() > date2.getTime(),
  isValidate: (date: Date) => date instanceof Date && !Number.isNaN(date.getTime()),
  locale: {
    getWeekFirstDay: (locale: string) => (locale.toLowerCase().startsWith("zh") ? 1 : 0),
    getWeekFirstDate: (locale: string, value: Date) => {
      const firstDay = locale.toLowerCase().startsWith("zh") ? 1 : 0;
      const diff = (value.getDay() - firstDay + 7) % 7;
      const next = new Date(value.getTime());
      next.setDate(next.getDate() - diff);
      return next;
    },
    getWeek: (_locale: string, value: Date) => {
      const start = new Date(value.getFullYear(), 0, 1);
      const dayOfYear = Math.floor((value.getTime() - start.getTime()) / 86_400_000) + 1;
      return Math.ceil((dayOfYear + start.getDay()) / 7);
    },
    getShortWeekDays: (locale: string) =>
      locale.toLowerCase().startsWith("zh")
        ? ["日", "一", "二", "三", "四", "五", "六"]
        : ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"],
    getShortMonths: (locale: string) =>
      locale.toLowerCase().startsWith("zh")
        ? ["1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月"]
        : ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    format: (_locale: string, date: Date, format: string) => formatNativeDate(date, format),
    parse: (_locale: string, text: string, _formats: string[]) => parseNativeDate(text),
  },
};

export const NativeDatePicker = DatePicker.generatePicker<Date>(nativeDateGenerateConfig);

export default NativeDatePicker;

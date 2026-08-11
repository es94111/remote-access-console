// 時區偏好工具：清單、格式化與 React hook。
// 偏好以 IANA 時區名稱存在伺服器端（每個帳號），前端以 localStorage 鏡像一份供快速讀取。

import { useSyncExternalStore } from 'react';
import { getTimezone, subscribeTimezone } from './api';

/** Intl.supportedValuesOf 不支援時的備用清單（涵蓋常見營運時區）。 */
const FALLBACK_TIMEZONES = [
  'UTC',
  'Pacific/Honolulu', 'America/Anchorage', 'America/Los_Angeles', 'America/Denver',
  'America/Chicago', 'America/New_York', 'America/Sao_Paulo', 'America/Mexico_City',
  'Europe/London', 'Europe/Paris', 'Europe/Berlin', 'Europe/Madrid', 'Europe/Rome',
  'Europe/Amsterdam', 'Africa/Cairo', 'Asia/Jerusalem', 'Asia/Dubai', 'Asia/Kolkata',
  'Asia/Bangkok', 'Asia/Jakarta', 'Asia/Shanghai', 'Asia/Hong_Kong', 'Asia/Taipei',
  'Asia/Singapore', 'Asia/Kuala_Lumpur', 'Asia/Manila', 'Asia/Tokyo', 'Asia/Seoul',
  'Australia/Perth', 'Australia/Sydney', 'Pacific/Auckland',
];

function supportedTimezones(): string[] {
  try {
    const zones = (Intl as unknown as { supportedValuesOf?: (k: string) => string[] })
      .supportedValuesOf?.('timeZone');
    if (Array.isArray(zones) && zones.length) return zones;
  } catch {
    /* 老瀏覽器無此 API，用備用清單 */
  }
  return FALLBACK_TIMEZONES;
}

/** 指定時區目前的 UTC offset（分鐘），供排序；無法解析回 0。 */
function tzOffsetMin(tz: string): number {
  try {
    const dtf = new Intl.DateTimeFormat('en-US', {
      timeZone: tz, hour12: false,
      year: 'numeric', month: '2-digit', day: '2-digit',
      hour: '2-digit', minute: '2-digit', second: '2-digit',
    });
    const parts = dtf.formatToParts(new Date());
    const get = (t: string) => Number(parts.find((p) => p.type === t)?.value);
    const utc = Date.UTC(get('year'), get('month') - 1, get('day'), get('hour'), get('minute'), get('second'));
    const now = new Date();
    return Math.round((utc - now.getTime()) / 60000);
  } catch {
    return 0;
  }
}

/** 指定時區的 GMT offset 標籤，例如「GMT+8」；無法解析回空字串。 */
export function tzGmtLabel(tz: string): string {
  try {
    const part = new Intl.DateTimeFormat('en-US', { timeZone: tz, timeZoneName: 'longOffset' })
      .formatToParts(new Date())
      .find((p) => p.type === 'timeZoneName');
    return part?.value ?? '';
  } catch {
    return '';
  }
}

export interface TimezoneOption {
  value: string;
  label: string;
}

/** 依目前 UTC offset 排序的 IANA 時區清單，標籤含 GMT offset 供選單辨識。 */
export const TIMEZONE_OPTIONS: TimezoneOption[] = supportedTimezones()
  .map((value) => ({ value, offset: tzOffsetMin(value) }))
  .sort((a, b) => a.offset - b.offset || a.value.localeCompare(b.value))
  .map(({ value }) => {
    const gmt = tzGmtLabel(value);
    return { value, label: gmt ? `${value}（${gmt}）` : value };
  });

/**
 * 伺服器以 UTC naive datetime 字串（"YYYY-MM-DD HH:MM:SS"，無時區標記）回傳日期欄位；
 * 依 ES 規範此格式會被當成瀏覽器本機時區解讀，需補上 Z 以 UTC 解讀，換算到使用者設定的
 * 時區才不會偏差。已含時區標記（Z 或 ±hh:mm）的字串原樣保留。
 */
const NAIVE_UTC_RE = /^\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d+)?$/;

/**
 * 將 ISO 時間字串格式化成 zh-TW 樣式（與 toLocaleString('zh-TW') 一致，含秒）。
 * tz 為空或無效時回退瀏覽器本機時區。
 */
export function formatDateTime(iso: string, tz?: string): string {
  const normalized = NAIVE_UTC_RE.test(iso) ? `${iso.replace(' ', 'T')}Z` : iso;
  const date = new Date(normalized);
  if (Number.isNaN(date.getTime())) return iso;
  const options: Intl.DateTimeFormatOptions = {
    year: 'numeric', month: 'numeric', day: 'numeric',
    hour: 'numeric', minute: 'numeric', second: 'numeric',
  };
  if (tz) options.timeZone = tz;
  try {
    return new Intl.DateTimeFormat('zh-TW', options).format(date);
  } catch {
    return date.toLocaleString('zh-TW');
  }
}

/** 目前登入者的時區偏好；空字串 = 使用瀏覽器預設。 */
export function useTimezone(): string {
  return useSyncExternalStore(subscribeTimezone, getTimezone, () => '');
}

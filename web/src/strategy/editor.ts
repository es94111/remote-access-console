import type { StrategyOption } from './catalog';

interface JsonEntry { value: unknown; raw: string }
export type JsonEntries = ReadonlyMap<string, JsonEntry>;
export type SettingsParse = { entries: JsonEntries } | { error: string };

// JSON.parse checks structure. Keep each property's original value text, so a
// form edit cannot round historical numbers or normalize their JSON types.
const jsonToken = /"(?:[^"\\]|\\[\s\S])*"|[^\x20\t\r\n"{}\[\],:]+|[{}\[\],:]/g;

export function parseSettings(text: string): SettingsParse {
  const error = '請輸入有效的 JSON 物件，例如 {"enable-audio": false}。';
  let parsed: unknown;
  try { parsed = JSON.parse(text); } catch { return { error }; }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return { error };

  const tokens = text.matchAll(jsonToken);
  const entries = new Map<string, JsonEntry>();
  tokens.next(); // opening brace
  for (let keyToken = tokens.next().value; keyToken && keyToken[0] !== '}'; keyToken = tokens.next().value) {
    const key: string = JSON.parse(keyToken[0]);
    if (entries.has(key)) return { error: `設定鍵 ${JSON.stringify(key)} 重複；每個鍵只能出現一次。` };
    tokens.next(); // colon
    const first = tokens.next().value!;
    let end = first;
    let depth = first[0] === '[' || first[0] === '{' ? 1 : 0;
    while (depth > 0) {
      end = tokens.next().value!;
      if (end[0] === '[' || end[0] === '{') depth++;
      if (end[0] === ']' || end[0] === '}') depth--;
    }
    entries.set(key, { value: (parsed as Record<string, unknown>)[key], raw: text.slice(first.index, end.index + end[0].length) });
    if (tokens.next().value?.[0] === '}') break;
  }
  return { entries };
}

export function serializeSettings(entries: JsonEntries): string {
  if (entries.size === 0) return '{}';
  return `{\n${[...entries].map(([key, { raw }]) => `  ${JSON.stringify(key)}: ${raw}`).join(',\n')}\n}`;
}

// Canonicalize object key order and string escapes while preserving number
// lexemes, so harmless formatting edits don't turn into historical value edits.
function comparableSource(raw: string): string {
  const tokens = [...raw.matchAll(jsonToken)].map(([token]) => token);
  let index = 0;

  const parse = (): string => {
    const token = tokens[index++];
    if (token === '[') {
      const values: string[] = [];
      while (tokens[index] !== ']') {
        values.push(parse());
        if (tokens[index] === ',') index++;
      }
      index++;
      return JSON.stringify(['array', values]);
    }
    if (token === '{') {
      const properties: Array<[string, string]> = [];
      while (tokens[index] !== '}') {
        const key = JSON.parse(tokens[index++]);
        index++; // colon
        properties.push([key, parse()]);
        if (tokens[index] === ',') index++;
      }
      index++;
      properties.sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0);
      return JSON.stringify(['object', properties]);
    }
    if (token.startsWith('"')) return JSON.stringify(['string', JSON.parse(token)]);
    return JSON.stringify(['primitive', token]);
  };

  return parse();
}

const rustTrim = (text: string) => text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');

function ipv4Bytes(text: string): number[] | null {
  const groups = text.split('.');
  if (groups.length !== 4) return null;
  const bytes = groups.map((group) => /^(?:0|[1-9]\d{0,2})$/.test(group) ? Number(group) : -1);
  return bytes.every((byte) => byte >= 0 && byte <= 255) ? bytes : null;
}

function ipFamily(address: string): 4 | 6 | null {
  if (!address.includes(':')) return ipv4Bytes(address) ? 4 : null;
  let groups = address;
  if (groups.includes('.')) {
    const lastColon = groups.lastIndexOf(':');
    const bytes = ipv4Bytes(groups.slice(lastColon + 1));
    if (lastColon < 0 || !bytes) return null;
    groups = `${groups.slice(0, lastColon + 1)}${((bytes[0] << 8) | bytes[1]).toString(16)}:${((bytes[2] << 8) | bytes[3]).toString(16)}`;
  }
  const compressed = groups.includes('::');
  if (compressed && groups.indexOf('::') !== groups.lastIndexOf('::')) return null;
  const [left, right = ''] = compressed ? groups.split('::') : [groups, ''];
  const parts = [...(left ? left.split(':') : []), ...(right ? right.split(':') : [])];
  if (!parts.every((part) => /^[\da-fA-F]{1,4}$/.test(part))) return null;
  if (compressed ? parts.length >= 8 : parts.length !== 8) return null;
  return 6;
}

function isIpNetwork(entry: string): boolean {
  const parts = entry.split('/');
  if (parts.length > 2) return false;
  const family = ipFamily(parts[0]);
  if (!family) return false;
  if (parts.length === 1) return true;
  if (!/^\d+$/.test(parts[1])) return false;
  const prefix = Number(parts[1]);
  return Number.isSafeInteger(prefix) && prefix >= 0 && prefix <= (family === 4 ? 32 : 128);
}

function isIpWhitelist(value: string): boolean {
  if (/[\p{Cc}\p{Cs}]/u.test(value)) return false;
  const text = value;
  if (text === '' || text === ',') return true;
  return text.split(',').every((part) => {
    const entry = rustTrim(part);
    return entry !== '' && !/[\p{White_Space};]/u.test(entry) && isIpNetwork(entry);
  });
}

export function fieldError(option: StrategyOption, { value, raw }: JsonEntry): string | undefined {
  switch (option.type) {
    case 'bool':
      if (typeof value !== 'boolean' && value !== 'Y' && value !== 'N') return '請使用 true、false 或舊格式字串 "Y"、"N"。';
      break;
    case 'enum':
      if (typeof value !== 'string' || !option.choices.includes(value)) {
        return `請選擇其中一項：${option.choices.join('、')}。`;
      }
      break;
    case 'number': {
      const digits = typeof value === 'string' ? value : raw;
      const number = Number(digits);
      // serde_json::Value::as_u64 rejects floating tokens even if they are
      // mathematically integral (e.g. 1.0, 1e0, -0).
      if (!/^[0-9]+$/.test(digits) || !Number.isSafeInteger(number) || number < option.min || number > option.max) {
        const unit = option.unit === 'minutes' ? '分鐘' : '連接埠';
        return `請輸入 ${option.min}–${option.max} 的整數${unit}。`;
      }
      break;
    }
    case 'string': {
      if (typeof value === 'string' && option.format === 'ip-whitelist' && isIpWhitelist(value)) break;
      if (typeof value === 'string' && option.format === 'id-whitelist' && !/[\p{Cc}\p{Cs}]/u.test(value)) {
        const text = rustTrim(value);
        if (text === '' || text === ',' || text.split(',').every((item) => {
          const id = rustTrim(item);
          return id !== '' && !/[\p{White_Space};]/u.test(id);
        })) break;
      }
      return option.format === 'ip-whitelist'
        ? '請輸入以逗號分隔的 IPv4／IPv6 位址或 CIDR 網段；每個項目都必須有效。'
        : '請輸入以逗號分隔的設備 ID；項目不可留空或包含空白、分號及控制字元。';
    }
  }
}

export function validateSettings(entries: JsonEntries, previous: JsonEntries, options: ReadonlyMap<string, StrategyOption>): Map<string, string> {
  const errors = new Map<string, string>();
  for (const [key, entry] of entries) {
    const old = previous.get(key);
    if (old && (old.raw === entry.raw || comparableSource(old.raw) === comparableSource(entry.raw))) continue;
    const option = options.get(key);
    const message = option ? fieldError(option, entry) : '不支援新增或修改此設定鍵；請保留原值或移除該鍵。';
    if (message) errors.set(key, message);
  }
  return errors;
}

export function formValue(option: StrategyOption, input: boolean | string): JsonEntry {
  // Invalid number text remains editable and is blocked before serialization.
  if (option.type === 'number') {
    const text = String(input);
    return /^[0-9]+$/.test(text)
      ? { value: Number(text), raw: String(Number(text)) }
      : { value: text, raw: JSON.stringify(text) };
  }
  return { value: input, raw: JSON.stringify(input) };
}

export function setFormValue(entries: JsonEntries, key: string, entry: JsonEntry | undefined): JsonEntries {
  const next = new Map(entries);
  if (entry === undefined) next.delete(key);
  else next.set(key, entry);
  return next;
}

export function formKeys(option: StrategyOption, entries: JsonEntries): string[] {
  const existing = [option.key, ...option.aliases].filter((key) => entries.has(key));
  return existing.length ? existing : [option.key];
}

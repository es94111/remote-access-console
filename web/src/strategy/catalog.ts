import snapshot from './catalog.v2.json' with { type: 'json' };

export const STRATEGY_CATEGORIES = ['permissions', 'security', 'session', 'network'] as const;
export type StrategyCategory = typeof STRATEGY_CATEGORIES[number];

interface StrategyOptionMetadata {
  readonly key: string;
  readonly aliases: readonly string[];
  readonly label: string;
  readonly category: StrategyCategory;
  readonly description: string;
  readonly min_client_version: string;
  readonly sensitive: boolean;
}

export type StrategyOption = StrategyOptionMetadata & (
  | { readonly type: 'bool'; readonly default: boolean }
  | { readonly type: 'enum'; readonly default: string; readonly choices: readonly string[] }
  | { readonly type: 'number'; readonly default: number; readonly min: number; readonly max: number; readonly unit: 'minutes' | 'port' }
  | { readonly type: 'string'; readonly default: string; readonly format: 'id-whitelist' | 'ip-whitelist' }
);

export interface StrategyCatalog {
  readonly version: number;
  /** Canonical settings only; aliases are metadata, not additional options. */
  readonly options: readonly StrategyOption[];
}

export type StrategyCatalogState =
  | { source: 'api'; catalog: StrategyCatalog }
  | { source: 'fallback'; catalog: StrategyCatalog; reason: 'unavailable' | 'legacy' | 'invalid'; apiVersion?: number };

function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function isText(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

function isKey(value: unknown): value is string {
  return typeof value === 'string' && /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/.test(value);
}

function isInteger(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value);
}

function isVersion(value: unknown): value is number {
  return isInteger(value) && value > 0;
}

function isOption(value: unknown): value is StrategyOption {
  if (!isObject(value)
    || !isKey(value.key)
    || !Array.isArray(value.aliases) || !value.aliases.every(isKey)
    || !isText(value.label) || !isText(value.description)
    || !STRATEGY_CATEGORIES.some((category) => category === value.category)
    || !isText(value.min_client_version) || !/^\d+\.\d+\.\d+$/.test(value.min_client_version)
    || typeof value.sensitive !== 'boolean') return false;

  switch (value.type) {
    case 'bool': return typeof value.default === 'boolean';
    case 'enum': return isText(value.default)
      && Array.isArray(value.choices) && value.choices.length > 0
      && value.choices.every(isText) && new Set(value.choices).size === value.choices.length
      && value.choices.includes(value.default);
    case 'number': return (value.unit === 'minutes' || value.unit === 'port')
      && isInteger(value.min) && value.min >= 0 && isInteger(value.max) && isInteger(value.default)
      && value.min <= value.default && value.default <= value.max;
    case 'string': return (value.format === 'id-whitelist' || value.format === 'ip-whitelist')
      && typeof value.default === 'string';
    default: return false;
  }
}

export function parseStrategyCatalog(payload: unknown): StrategyCatalog | null {
  if (!isObject(payload) || !isVersion(payload.version)
    || !Array.isArray(payload.options) || payload.options.length === 0) return null;

  const names = new Set<string>();
  const options: StrategyOption[] = [];
  for (const raw of payload.options) {
    if (!isOption(raw)) return null;
    for (const name of [raw.key, ...raw.aliases]) {
      if (names.has(name)) return null;
      names.add(name);
    }
    options.push(raw);
  }
  return { version: payload.version, options };
}

// Generated from the BE-API-21 catalog. Keep the validated snapshot and API
// contract in sync; legacy aliases remain separate from canonical settings.
export const STRATEGY_CATALOG_SNAPSHOT_VERSION = 2;
const validatedSnapshot = parseStrategyCatalog(snapshot);
if (!validatedSnapshot || validatedSnapshot.version !== STRATEGY_CATALOG_SNAPSHOT_VERSION) {
  throw new Error('Invalid bundled strategy catalog snapshot');
}
export const fallbackCatalog: StrategyCatalog = validatedSnapshot;

/** A compatible API payload wins even if its version differs from the snapshot. */
export async function loadStrategyCatalog(fetchCatalog: () => Promise<unknown>): Promise<StrategyCatalogState> {
  let payload: unknown;
  try {
    payload = await fetchCatalog();
  } catch {
    return { source: 'fallback', catalog: fallbackCatalog, reason: 'unavailable' };
  }
  const catalog = parseStrategyCatalog(payload);
  if (catalog) return { source: 'api', catalog };

  if (isObject(payload) && !('version' in payload) && Array.isArray(payload.options)) {
    return { source: 'fallback', catalog: fallbackCatalog, reason: 'legacy' };
  }
  const apiVersion = isObject(payload) && isVersion(payload.version) ? payload.version : undefined;
  return { source: 'fallback', catalog: fallbackCatalog, reason: 'invalid', apiVersion };
}

/** Look up existing JSON keys without rewriting their original spellings. */
export function indexStrategyOptions(catalog: StrategyCatalog): ReadonlyMap<string, StrategyOption> {
  const byKey = new Map<string, StrategyOption>();
  for (const option of catalog.options) {
    byKey.set(option.key, option);
    for (const alias of option.aliases) byKey.set(alias, option);
  }
  return byKey;
}

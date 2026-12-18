// The list only needs top-level keys. Never pass setting values to its summary or search.
export function readStrategyKeys(settings: string): string[] | null {
  try {
    const parsed: unknown = JSON.parse(settings);
    if (parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed)) {
      return Object.keys(parsed);
    }
  } catch {
    // Unreadable legacy settings still leave the strategy and its actions available.
  }
  return null;
}

export function strategyKeyLabels(keys: string[], labels?: ReadonlyMap<string, string>) {
  return keys.map((key) => ({ key, label: labels?.get(key)?.trim() || key }));
}

export function matchesStrategyKey(keys: string[] | null, query: string): boolean {
  const term = query.trim().toLowerCase();
  return term === '' || (keys?.some((key) => key.toLowerCase().includes(term)) ?? false);
}

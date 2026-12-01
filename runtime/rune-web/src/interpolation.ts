// ============================================================================
// Template interpolation — {expr} expansion in text/attributes
// ============================================================================

import { evaluateExpression, resolvePath } from './expression';
import { decodeEscapes, expandPercentI18n, valueToString } from './utils';
import type { Scope } from './types';

/**
 * Interpolate `{expression}` placeholders in a template string.
 * Handles nested interpolation and escape sequences.
 */
export function interpolate(template: string, scope: Scope, nested = false): string {
  const OPEN = '\uE000';
  const CLOSE = '\uE001';
  return expandPercentI18n(decodeEscapes(String(template || '')))
    .replace(/\{([^}]+)\}/g, function (match: string, expr: string) {
      const path = expr.trim();
      if (nested && (/^["']/.test(path) || (path.includes(':') && !path.includes('?')) || path.includes('\n'))) {
        return match;
      }
      const i18nValue = /^i18n(?:\.[A-Za-z0-9_$-]+)+$/.test(path)
        ? resolvePath(path, scope)
        : undefined;
      if (nested && i18nValue === undefined && /^[A-Za-z_$][\w$.[\]-]*$/.test(path) && resolvePath(path, scope) === undefined) {
        return match;
      }
      const resolved = valueToString(i18nValue === undefined ? evaluateExpression(expr, scope) : i18nValue);
      return resolved.includes('{') && resolved.includes('}')
        ? interpolate(resolved, scope, true)
        : resolved;
    })
    .replace(new RegExp(OPEN, 'g'), '{')
    .replace(new RegExp(CLOSE, 'g'), '}');
}

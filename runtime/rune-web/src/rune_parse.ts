// ============================================================================
// Generic Rune document parser for Rune-Web & Vect (`rune.parse(source)`)
// Mirrors native `rune.parse` output:
//   { sections: [{ kind, name, path, kv, series }] }
// ============================================================================

import { expressionDepth } from './rune_fmt';

export interface ParsedRuneSection {
  kind: string;
  name: string;
  path: string[];
  kv: Record<string, unknown>;
  series: Record<string, unknown[]>;
}

export interface ParsedRuneDocument {
  sections: ParsedRuneSection[];
}

function unquote(val: string): string {
  const t = val.trim();
  if (t.length >= 2 && ((t[0] === '"' && t[t.length - 1] === '"') || (t[0] === "'" && t[t.length - 1] === "'"))) {
    return t.slice(1, -1);
  }
  return t;
}

function parseScalarValue(raw: string): unknown {
  const t = raw.trim();
  if (t === '') return '';
  if (t === 'true') return true;
  if (t === 'false') return false;
  if (t === 'null') return null;
  if (/^-?(?:0|[1-9]\d*)(?:\.\d+)?$/.test(t)) return Number(t);
  if ((t.startsWith('{') && t.endsWith('}')) || (t.startsWith('[') && t.endsWith(']'))) {
    try {
      return JSON.parse(t);
    } catch {
      return t;
    }
  }
  return unquote(t);
}

function findUnquotedEq(line: string): number {
  let quote: string | null = null;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (escaped) { escaped = false; continue; }
    if (quote && ch === '\\') { escaped = true; continue; }
    if (ch === '"' || ch === "'") {
      quote = quote === ch ? null : quote ?? ch;
      continue;
    }
    if (!quote && ch === '=') {
      const prev = i > 0 ? line[i - 1] : '';
      const next = i + 1 < line.length ? line[i + 1] : '';
      if (prev !== '=' && prev !== '!' && prev !== '<' && prev !== '>' && next !== '=') {
        return i;
      }
    }
  }
  return -1;
}

function leadingIndent(line: string): number {
  let n = 0;
  for (const ch of line) {
    if (ch === ' ' || ch === '\t') n++;
    else break;
  }
  return n;
}

function resolveSeriesList(
  series: Record<string, unknown[]>,
  path: string[],
): unknown[] | null {
  if (path.length === 0) return null;
  let list: unknown[] | undefined = series[path[0]];
  if (!list) return null;
  for (let i = 1; i < path.length; i++) {
    const key = path[i];
    let found: unknown[] | undefined;
    for (let j = list.length - 1; j >= 0; j--) {
      const item = list[j];
      if (item && typeof item === 'object' && !Array.isArray(item) && Object.prototype.hasOwnProperty.call(item, key)) {
        const sub = (item as Record<string, unknown>)[key];
        if (Array.isArray(sub)) {
          found = sub;
          break;
        }
      }
    }
    if (!found) return null;
    list = found;
  }
  return list;
}

/**
 * Parses Rune source into structured sections (`kind`, `name`, `path`, `kv`, `series`),
 * matching the native `rune.parse` builtin schema.
 */
export function parseRuneSource(source: string): ParsedRuneDocument {
  const sections: ParsedRuneSection[] = [];
  const rawLines = String(source ?? '').replace(/\r\n/g, '\n').split('\n');
  let current: ParsedRuneSection | null = null;
  let seriesStack: Array<{ indent: number; path: string[] }> = [];
  let multilineKey: string | null = null;
  let multilineBuf: string[] = [];

  for (let i = 0; i < rawLines.length; i++) {
    const raw = rawLines[i];
    const trimmed = raw.trim();

    if (multilineKey !== null) {
      if (trimmed === '') {
        if (current) current.kv[multilineKey] = multilineBuf.join('\n');
        multilineKey = null;
        multilineBuf = [];
      } else {
        multilineBuf.push(raw.trimStart());
      }
      continue;
    }

    if (trimmed === '' || trimmed.startsWith('#')) {
      continue;
    }

    if (trimmed.startsWith('@')) {
      const path = trimmed.slice(1).split('/').map(s => s.trim()).filter(Boolean);
      current = {
        kind: path[0] || '',
        name: path.length > 1 ? path.slice(1).join('/') : '',
        path,
        kv: {},
        series: {},
      };
      sections.push(current);
      seriesStack = [];
      continue;
    }

    if (!current) continue;

    const indent = leadingIndent(raw);
    const isIndented = indent > 0;
    const isInSeries = seriesStack.some(s => indent > s.indent);

    // Raw multiline key: `key >`
    if (!isInSeries && trimmed.endsWith('>') && !trimmed.includes('=') && !trimmed.startsWith('if ')) {
      multilineKey = trimmed.slice(0, -1).trim();
      multilineBuf = [];
      seriesStack = [];
      continue;
    }

    // Block/series header (`key:` or nested `if ...:` / `else:` / `for ...:` / `match ...:`)
    if (trimmed.endsWith(':')) {
      const key = trimmed.slice(0, -1).trim();
      while (seriesStack.length > 0 && indent <= seriesStack[seriesStack.length - 1].indent) {
        seriesStack.pop();
      }
      if (seriesStack.length === 0) {
        if (!current.series[key]) current.series[key] = [];
        seriesStack.push({ indent, path: [key] });
      } else {
        const parentPath = seriesStack[seriesStack.length - 1].path;
        const parentList = resolveSeriesList(current.series, parentPath);
        if (parentList) {
          const nested: Record<string, unknown[]> = { [key]: [] };
          parentList.push(nested);
          seriesStack.push({ indent, path: [...parentPath, key] });
        } else {
          if (!current.series[key]) current.series[key] = [];
          seriesStack.push({ indent, path: [key] });
        }
      }
      continue;
    }

    // Indented item inside active series
    if (isIndented && seriesStack.length > 0) {
      while (seriesStack.length > 0 && indent <= seriesStack[seriesStack.length - 1].indent) {
        seriesStack.pop();
      }
      if (seriesStack.length > 0) {
        const list = resolveSeriesList(current.series, seriesStack[seriesStack.length - 1].path);
        if (list) {
          let itemText = trimmed;
          // Collect balanced multi-line expressions/JSON inside series items
          while (expressionDepth(itemText) > 0 && i + 1 < rawLines.length && !rawLines[i + 1].trim().startsWith('@')) {
            i++;
            itemText += '\n' + rawLines[i].trimEnd();
          }
          if (itemText.startsWith('- ') && !itemText.startsWith('--')) {
            itemText = itemText.slice(2).trim();
          }
          // Parse standalone JSON object items (e.g. @Model blocks:/shapes:) while preserving string statements
          if (itemText.startsWith('{') && itemText.endsWith('}')) {
            try {
              list.push(JSON.parse(itemText));
              continue;
            } catch {
              // Keep as string statement if not pure JSON
            }
          }
          list.push(itemText);
          continue;
        }
      }
    } else {
      seriesStack = [];
    }

    // Section-level `key = value` (supporting multi-line JSON objects/arrays)
    const eqIdx = findUnquotedEq(trimmed);
    if (eqIdx > 0) {
      const key = trimmed.slice(0, eqIdx).trim();
      let val = trimmed.slice(eqIdx + 1).trim();
      if ((val.startsWith('{') || val.startsWith('[')) && expressionDepth(val) > 0) {
        while (expressionDepth(val) > 0 && i + 1 < rawLines.length && !rawLines[i + 1].trim().startsWith('@')) {
          i++;
          val += '\n' + rawLines[i].trimEnd();
        }
      }
      current.kv[key] = parseScalarValue(val);
    }
  }

  if (multilineKey !== null && current) {
    current.kv[multilineKey] = multilineBuf.join('\n');
  }

  return { sections };
}

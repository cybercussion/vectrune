// ============================================================================
// Conservative, idempotent Rune source formatter (Web port of `vectrune fmt`)
// Mirrors `src/cli/formatting.rs` so generated Rune code matches native
// `vectrune fmt --line-width <N>` formatting without long lines.
// ============================================================================

interface ExprToken {
  text: string;
  start: number;
  end: number;
}

type Literal =
  | { kind: 'object'; fields: Array<[string, Literal]> }
  | { kind: 'array'; items: Literal[] }
  | { kind: 'scalar'; value: string | number | boolean | null };

const WORD_START_RE = /^[\p{L}\p{N}_$"'`]/u;
const IDENT_CHAR_RE = /^[\p{L}\p{N}_$]$/u;
const INDEX_PREV_END_RE = /[\p{L}\p{N}_\])]$/u;

const TWO_CHAR_OPS = new Set([
  '==', '!=', '<=', '>=', '&&', '||',
  '+=', '-=', '*=', '/=', '++', '--',
  '=>', '??', '?.',
]);

const ASSIGN_OPS = new Set(['=', '+=', '-=', '*=', '/=']);

const SPACED_OPS = new Set([
  '=', '===', '!==', '==', '!=', '<=', '>=', '<', '>', '&&', '||', '?', '+', '-', '*', '/', '%',
]);

const UNARY_PREV = new Set(['', '(', '[', '{', ',', ':', '=', '?', '+', '-', '*', '/']);

function charLen(s: string): number {
  let n = 0;
  for (const _ of s) n++;
  return n;
}

function splitRustLines(source: string): string[] {
  if (source.length === 0) return [];
  const lines = source.split(/\r?\n/);
  if (source.endsWith('\n')) lines.pop();
  return lines;
}

export function expressionTokens(source: string): ExprToken[] {
  const tokens: ExprToken[] = [];
  let i = 0;
  const len = source.length;
  while (i < len) {
    const ch = source[i];
    if (/\s/.test(ch)) {
      i++;
      continue;
    }
    const start = i;
    let end = i + 1;
    if (ch === '"' || ch === "'" || ch === '`') {
      let escaped = false;
      i++;
      while (i < len) {
        const next = source[i];
        i++;
        end = i;
        if (escaped) {
          escaped = false;
        } else if (next === '\\') {
          escaped = true;
        } else if (next === ch) {
          break;
        }
      }
      tokens.push({ text: source.slice(start, end), start, end });
      continue;
    }
    if (
      (ch >= '0' && ch <= '9') ||
      (ch === '.' && i + 1 < len && source[i + 1] >= '0' && source[i + 1] <= '9')
    ) {
      if (ch === '0' && end < len && /[xXbBoO]/.test(source[end])) {
        end++;
        while (end < len && /[0-9a-fA-F_]/.test(source[end])) end++;
      } else {
        while (end < len && source[end] >= '0' && source[end] <= '9') end++;
        if (ch !== '.' && end < len && source[end] === '.') {
          end++;
          while (end < len && source[end] >= '0' && source[end] <= '9') end++;
        }
        if (end < len && (source[end] === 'e' || source[end] === 'E')) {
          end++;
          if (end < len && (source[end] === '+' || source[end] === '-')) end++;
          while (end < len && source[end] >= '0' && source[end] <= '9') end++;
        }
      }
      i = end;
      tokens.push({ text: source.slice(start, end), start, end });
      continue;
    }
    if (IDENT_CHAR_RE.test(ch)) {
      while (end < len && IDENT_CHAR_RE.test(source[end])) end++;
      i = end;
      tokens.push({ text: source.slice(start, end), start, end });
      continue;
    }
    if (i + 1 < len && TWO_CHAR_OPS.has(source.slice(i, i + 2))) {
      end = i + 2;
      if (source[end] === '=' && /^[=!]=$/.test(source.slice(i, end))) end++;
    }
    i = end;
    tokens.push({ text: source.slice(start, end), start, end });
  }
  return tokens;
}

export function expressionDepth(source: string): number {
  let depth = 0;
  for (const tok of expressionTokens(source)) {
    if (tok.text === '{' || tok.text === '[' || tok.text === '(') depth++;
    else if (tok.text === '}' || tok.text === ']' || tok.text === ')') depth--;
  }
  return depth;
}

function topLevelTernaryTokens(tokens: ExprToken[]): [number, number] {
  let depth = 0;
  let questions = 0;
  let colons = 0;
  for (const tok of tokens) {
    if (tok.text === '(' || tok.text === '[' || tok.text === '{') depth++;
    else if (tok.text === ')' || tok.text === ']' || tok.text === '}') depth--;
    else if (tok.text === '?' && depth === 0) questions++;
    else if (tok.text === ':' && depth === 0) colons++;
  }
  return [questions, colons];
}

function leadingWhitespaceCount(line: string): number {
  let count = 0;
  for (const ch of line) {
    if (/\s/.test(ch)) count++;
    else break;
  }
  return count;
}

function collectLogicContinuation(line: string, lines: string[], cursor: { idx: number }): string {
  const indent = leadingWhitespaceCount(line);
  const trimmed = line.trim();
  if (trimmed.startsWith('#')) return line;
  const isIf = trimmed.startsWith('if ');
  const initTokens = expressionTokens(trimmed);
  const isAssignment = initTokens.some(t => ASSIGN_OPS.has(t.text));
  if (!isIf && !isAssignment) return line;

  let current = line;
  let continued = false;
  while (true) {
    const tokens = expressionTokens(current);
    const last = tokens.length > 0 ? tokens[tokens.length - 1].text : '';
    const [questions, colons] = topLevelTernaryTokens(tokens);
    const pendingTernary = questions > colons;
    const depth = expressionDepth(current);
    const headerComplete = isIf && last === ':' && depth === 0 && colons > questions;
    if (headerComplete) break;

    const required =
      ASSIGN_OPS.has(last) ||
      last === '||' ||
      last === '&&' ||
      last === '?' ||
      (last === ':' && questions > 0 && colons <= questions) ||
      (isIf && depth > 0) ||
      (continued && depth > 0);

    const next = cursor.idx < lines.length ? lines[cursor.idx] : undefined;
    const nextText = next !== undefined ? next.trim() : '';
    const startsOperator =
      nextText.startsWith('||') ||
      nextText.startsWith('&&') ||
      (nextText.startsWith('?') && !nextText.startsWith('??')) ||
      (pendingTernary && nextText.startsWith(':'));

    if (!required && !startsOperator) break;

    const valid =
      next !== undefined &&
      nextText.length > 0 &&
      !nextText.startsWith('#') &&
      leadingWhitespaceCount(next) > indent;
    if (!valid) break;

    current += ' ' + nextText;
    cursor.idx++;
    continued = true;
  }
  return current;
}

function assignmentIndex(line: string): number {
  let quoted = false;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quoted && ch === '\\') {
      escaped = true;
      continue;
    }
    if (ch === '"') quoted = !quoted;
    if (!quoted && ch === '=') return i;
  }
  return -1;
}

function compactExpression(source: string): string {
  const tokens = expressionTokens(source);
  let result = '';
  let previousWord = false;
  let previous = '';
  for (const tok of tokens) {
    const text = tok.text;
    const word = WORD_START_RE.test(text);
    if (word && previousWord && !result.endsWith(' ')) {
      result += ' ';
    }
    const unary = (text === '+' || text === '-') && UNARY_PREV.has(previous);
    if (SPACED_OPS.has(text) && !unary) {
      if (result.length > 0 && !result.endsWith(' ')) result += ' ';
      result += text + ' ';
    } else {
      result += text;
      if (text === ',' || text === ':') result += ' ';
    }
    previousWord = word;
    previous = text;
  }
  return result.trimEnd();
}

function formatControlExpression(line: string, width: number, newline: string): string | null {
  const indent = leadingWhitespaceCount(line);
  const text = line.trim();
  if (text.startsWith('#')) return null;
  const isIf = text.startsWith('if ') && text.endsWith(':');
  let compact = compactExpression(text);
  if (isIf && !compact.startsWith('if ')) {
    compact = compact.slice(0, 2) + ' ' + compact.slice(2);
  }
  if (indent + charLen(compact) <= width) return null;

  const tokens = expressionTokens(compact);
  const assignIdx = tokens.findIndex(t => ASSIGN_OPS.has(t.text));
  if (!isIf && assignIdx < 0) return null;

  let depth = 0;
  let pending = 0;
  const breaks: ExprToken[] = [];
  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.text === '(' || tok.text === '[' || tok.text === '{') {
      depth++;
    } else if (tok.text === ')' || tok.text === ']' || tok.text === '}') {
      depth--;
    } else if (tok.text === '?' && depth === 0 && !isIf && assignIdx >= 0 && i > assignIdx) {
      pending++;
      breaks.push(tok);
    } else if (tok.text === ':' && depth === 0 && pending > 0) {
      pending--;
      breaks.push(tok);
    } else if ((tok.text === '||' || tok.text === '&&') && depth === 0 && isIf) {
      breaks.push(tok);
    }
  }

  if (breaks.length === 0) {
    if (assignIdx < 0 || isIf) return null;
    const op = tokens[assignIdx];
    const rhs = compact.slice(op.end).trim();
    if (!rhs || indent + 4 + charLen(rhs) > width) return null;
    return ' '.repeat(indent) + compact.slice(0, op.end) + newline + ' '.repeat(indent + 4) + rhs;
  }

  let result = ' '.repeat(indent);
  let start = 0;
  for (const tok of breaks) {
    result += compact.slice(start, tok.start).trim();
    result += newline + ' '.repeat(indent + 4);
    start = tok.start;
  }
  result += compact.slice(start).trim();
  return result;
}

function formatExpression(
  source: string,
  indent: number,
  prefix: number,
  width: number,
  newline: string,
): string {
  const compact = compactExpression(source);
  if (prefix + charLen(compact) <= width) return compact;

  const tokens = expressionTokens(compact);
  const openIdx = tokens.findIndex((tok, i) => {
    if (tok.text === '{' || tok.text === '(') return true;
    if (tok.text === '[') {
      return i === 0 || !INDEX_PREV_END_RE.test(tokens[i - 1].text);
    }
    return false;
  });
  if (openIdx < 0) return compact;

  const start = tokens[openIdx].start;
  let depth = 0;
  const entries: string[] = [];
  let entryStart = start + 1;
  let closePos = -1;

  for (let i = openIdx; i < tokens.length; i++) {
    const tok = tokens[i];
    if (tok.text === '{' || tok.text === '[' || tok.text === '(') {
      depth++;
    } else if (tok.text === '}' || tok.text === ']' || tok.text === ')') {
      depth--;
      if (depth === 0) {
        entries.push(compact.slice(entryStart, tok.start).trim());
        closePos = tok.start;
        break;
      }
    } else if (tok.text === ',' && depth === 1) {
      entries.push(compact.slice(entryStart, tok.start).trim());
      entryStart = tok.start + 1;
    }
  }

  if (closePos < 0 || entries.every(e => e.length === 0)) return compact;
  if (
    entries.length === 1 &&
    tokens[openIdx].text === '(' &&
    !formatExpression(entries[0], indent + 4, indent + 4, width, newline).includes('\n')
  ) {
    return compact;
  }

  let result = compact.slice(0, start + 1) + newline;
  for (let i = 0; i < entries.length; i++) {
    result += ' '.repeat(indent + 4);
    result += formatExpression(entries[i], indent + 4, indent + 4, width, newline);
    if (i + 1 < entries.length) result += ',';
    result += newline;
  }
  result += ' '.repeat(indent) + compact.slice(closePos);
  return result;
}

// ---------------------------------------------------------------------------
// Order-preserving JSON literal parser (matches serde Literal in formatting.rs)
// ---------------------------------------------------------------------------

interface ParseResult {
  ok: boolean;
  eof: boolean;
  value?: Literal;
}

function parseJsonLiteral(source: string): ParseResult {
  let pos = 0;
  const len = source.length;
  let sawEof = false;

  const skipWs = () => {
    while (pos < len && (source[pos] === ' ' || source[pos] === '\t' || source[pos] === '\n' || source[pos] === '\r')) {
      pos++;
    }
  };

  const fail = (eof: boolean): null => {
    if (eof) sawEof = true;
    return null;
  };

  const parseString = (): string | null => {
    if (pos >= len) return fail(true);
    if (source[pos] !== '"') return fail(false);
    const start = pos;
    pos++;
    while (pos < len) {
      const ch = source[pos];
      if (ch === '\\') {
        pos += 2;
        if (pos > len) return fail(true);
        continue;
      }
      if (ch === '"') {
        pos++;
        try {
          return JSON.parse(source.slice(start, pos));
        } catch {
          return fail(false);
        }
      }
      if (ch < ' ') return fail(false);
      pos++;
    }
    return fail(true);
  };

  const parseValue = (): Literal | null => {
    skipWs();
    if (pos >= len) return fail(true);
    const ch = source[pos];
    if (ch === '{') {
      pos++;
      const fields: Array<[string, Literal]> = [];
      skipWs();
      if (pos >= len) return fail(true);
      if (source[pos] === '}') {
        pos++;
        return { kind: 'object', fields };
      }
      while (true) {
        skipWs();
        if (pos >= len) return fail(true);
        const key = parseString();
        if (key === null) return null;
        skipWs();
        if (pos >= len) return fail(true);
        if (source[pos] !== ':') return fail(false);
        pos++;
        const val = parseValue();
        if (val === null) return null;
        fields.push([key, val]);
        skipWs();
        if (pos >= len) return fail(true);
        if (source[pos] === ',') {
          pos++;
          continue;
        }
        if (source[pos] === '}') {
          pos++;
          return { kind: 'object', fields };
        }
        return fail(false);
      }
    }
    if (ch === '[') {
      pos++;
      const items: Literal[] = [];
      skipWs();
      if (pos >= len) return fail(true);
      if (source[pos] === ']') {
        pos++;
        return { kind: 'array', items };
      }
      while (true) {
        const val = parseValue();
        if (val === null) return null;
        items.push(val);
        skipWs();
        if (pos >= len) return fail(true);
        if (source[pos] === ',') {
          pos++;
          continue;
        }
        if (source[pos] === ']') {
          pos++;
          return { kind: 'array', items };
        }
        return fail(false);
      }
    }
    if (ch === '"') {
      const s = parseString();
      if (s === null) return null;
      return { kind: 'scalar', value: s };
    }
    if (source.startsWith('true', pos)) {
      pos += 4;
      return { kind: 'scalar', value: true };
    }
    if (source.startsWith('false', pos)) {
      pos += 5;
      return { kind: 'scalar', value: false };
    }
    if (source.startsWith('null', pos)) {
      pos += 4;
      return { kind: 'scalar', value: null };
    }
    if (ch === '-' || (ch >= '0' && ch <= '9')) {
      const match = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(source.slice(pos));
      if (!match) return fail(false);
      pos += match[0].length;
      const num = Number(match[0]);
      if (!Number.isFinite(num)) return fail(false);
      return { kind: 'scalar', value: num };
    }
    return fail(false);
  };

  const val = parseValue();
  if (val === null) return { ok: false, eof: sawEof };
  skipWs();
  if (pos !== len) return { ok: false, eof: false };
  return { ok: true, eof: false, value: val };
}

function isWrappableLiteral(lit: Literal): boolean {
  if (lit.kind === 'object') return true;
  if (lit.kind === 'array') {
    return lit.items.some(item => item.kind === 'object' || item.kind === 'array');
  }
  return false;
}

function compactLiteral(lit: Literal): string {
  if (lit.kind === 'object') {
    return (
      '{' +
      lit.fields.map(([k, v]) => `${JSON.stringify(k)}:${compactLiteral(v)}`).join(',') +
      '}'
    );
  }
  if (lit.kind === 'array') {
    return '[' + lit.items.map(compactLiteral).join(',') + ']';
  }
  return JSON.stringify(lit.value);
}

function formatLiteral(
  lit: Literal,
  indent: number,
  prefixWidth: number,
  lineWidth: number,
  newline: string,
): string {
  const compact = compactLiteral(lit);
  if (prefixWidth + charLen(compact) + 1 <= lineWidth) return compact;

  let open: string;
  let close: string;
  let entries: Array<[string, Literal]>;
  if (lit.kind === 'object') {
    open = '{';
    close = '}';
    entries = lit.fields.map(([k, v]) => [`${JSON.stringify(k)}: `, v]);
  } else if (lit.kind === 'array') {
    open = '[';
    close = ']';
    entries = lit.items.map(v => ['', v]);
  } else {
    return compact;
  }

  if (entries.length === 0) return compact;

  let output = open + newline;
  for (let i = 0; i < entries.length; i++) {
    const [prefix, value] = entries[i];
    output += ' '.repeat(indent + 4);
    output += prefix;
    output += formatLiteral(value, indent + 4, indent + 4 + charLen(prefix), lineWidth, newline);
    if (i + 1 < entries.length) output += ',';
    output += newline;
  }
  output += ' '.repeat(indent) + close;
  return output;
}

/**
 * Formats Rune source code conservatively, matching `vectrune fmt --line-width`.
 * Defaults to 100 columns (minimum 20). Preserves comments, view/style/raw blocks,
 * and key order in JSON objects.
 */
export function formatRuneSource(source: string, lineWidth = 100): string {
  const width = Math.max(20, Math.round(Number.isFinite(lineWidth) ? lineWidth : 100));
  const nlIdx = source.indexOf('\n');
  const newline = nlIdx > 0 && source[nlIdx - 1] === '\r' ? '\r\n' : '\n';

  let output = '';
  let runBlock = false;
  const levels: number[] = [];
  let raw = false;
  let logic = false;

  const lines = splitRustLines(source);
  const cursor = { idx: 0 };

  while (cursor.idx < lines.length) {
    let line = lines[cursor.idx++];
    if (logic && line.length > 0 && /\s/.test(line[0]) && !raw) {
      line = collectLogicContinuation(line, lines, cursor);
    }

    const startsWs = line.length > 0 && /\s/.test(line[0]);
    const controlExpression =
      logic && startsWs ? formatControlExpression(line, width, newline) : null;

    if (line.startsWith('@')) {
      const firstPart = line.slice(1).split('/')[0];
      logic = firstPart !== undefined && firstPart.trim() === 'Logic';
      raw = false;
      runBlock = false;
      output += '@' + line.slice(1).split('/').map(p => p.trim()).join('/');
    } else if (raw) {
      output += line;
      if (line.length === 0) raw = false;
    } else if (line.trim().length === 0) {
      output += line;
    } else if (!startsWs) {
      const trimmed = line.trimEnd();
      runBlock = trimmed === 'run:' || trimmed === 'setup:' || trimmed === 'teardown:';
      levels.length = 0;
      raw = trimmed.endsWith('>');
      if (!trimmed.startsWith('#')) {
        const eqIdx = assignmentIndex(trimmed);
        if (eqIdx >= 0) {
          const lhs = trimmed.slice(0, eqIdx).trim();
          output += lhs + ' = ';
          let value = trimmed.slice(eqIdx + 1).trim();
          if (value.startsWith('{') || value.startsWith('[')) {
            while (true) {
              const parsed = parseJsonLiteral(value);
              if (parsed.ok || !parsed.eof) break;
              if (cursor.idx >= lines.length || lines[cursor.idx].startsWith('@')) break;
              value += newline + lines[cursor.idx++].trimEnd();
            }
          }
          const prefixWidth = charLen(lhs) + 3;
          if (value.includes('\n') || prefixWidth + charLen(value) > width) {
            const parsed = parseJsonLiteral(value);
            if (parsed.ok && parsed.value && isWrappableLiteral(parsed.value)) {
              output += formatLiteral(parsed.value, 0, prefixWidth, width, newline);
            } else {
              output += value;
            }
          } else {
            output += value;
          }
        } else {
          output += trimmed;
        }
      } else {
        output += line;
      }
    } else if (controlExpression !== null) {
      output += controlExpression;
    } else if (
      logic &&
      !line.trimStart().startsWith('#') &&
      !line.trimStart().startsWith('call ') &&
      !line.trimEnd().endsWith(':') &&
      (line.includes('{') ||
        (() => {
          const eq = assignmentIndex(line);
          return eq >= 0 && line.slice(eq + 1).trimStart().startsWith('[');
        })() ||
        expressionDepth(line) > 0)
    ) {
      const indent = line.length - line.trimStart().length;
      let expr = line.trim();
      while (expressionDepth(expr) > 0) {
        if (cursor.idx >= lines.length || lines[cursor.idx].startsWith('@')) break;
        expr += ' ' + lines[cursor.idx++].trim();
      }
      output += ' '.repeat(indent);
      output += formatExpression(expr, indent, indent, width, newline);
    } else if (runBlock) {
      const indent = leadingWhitespaceCount(line);
      while (levels.length > 0 && levels[levels.length - 1] > indent) {
        levels.pop();
      }
      if (levels.length === 0 || levels[levels.length - 1] !== indent) {
        levels.push(indent);
      }
      output += '    '.repeat(levels.length) + line.trimStart();
    } else {
      output += line;
    }
    output += newline;
  }

  return output;
}

import { describe, expect, it } from 'vitest';
import { formatRuneSource, expressionTokens } from '../src/rune_fmt';
import { evaluateCoreExpression, parseCoreExpression } from '../src/core_expression';

describe('formatRuneSource (web port of vectrune fmt)', () => {
  it('leaves logic comments intact even when they contain =', () => {
    const source = '@Logic/game\nstate:\n    # a long explanation = this is only a comment\n    x = 1\n';
    expect(formatRuneSource(source, 35)).toBe(source);
  });

  it('wraps multiline conditions, preserves CRLF, and is idempotent', () => {
    const source = '@Logic/game\r\naction update:\r\n    if !ready || waiting || complete:\r\n        value = ready ? 123456 : 654321\r\n';
    const formatted = formatRuneSource(source, 30);
    expect(formatted).toContain('    if !ready\r\n        || waiting');
    expect(formatted).toContain('\r\n            ? 123456');
    expect(formatted.replace(/\r\n/g, '')).not.toContain('\n');
    expect(formatRuneSource(formatted, 30)).toBe(formatted);
  });

  it('preserves numbers, strings, and indexing tokens', () => {
    const source =
      '@Logic/game\nstate:\n' +
      '    data = {"tiny":1e-3,"negative":-0.25,"index":items[2],"literal":"braces { and \\"quotes\\""}\n';
    const formatted = formatRuneSource(source, 45);
    expect(formatted).toContain('1e-3');
    expect(formatted).toContain('items[2]');
    expect(expressionTokens(formatted).map(t => t.text)).toEqual(
      expressionTokens(source).map(t => t.text),
    );
    expect(formatRuneSource(formatted, 45)).toBe(formatted);
  });

  it('treats width as a target and preserves opaque @Raw and call lines', () => {
    const source =
      '@Data\n' +
      'value = {"label":"This single string is deliberately longer than the line width"}\n' +
      '@Logic/game\n' +
      'state:\n' +
      '    data = {"x":1,"y":2,"label":"keep this expression intact"}\n' +
      'action tick:\n' +
      '    data = {"x":1,"y":2,"label":"keep this expression intact"}\n' +
      '    call update {"jump":true,"notice":"keep command argument spacing"}\n' +
      '@Raw\n' +
      'source >\n' +
      '    data = {"x":1,"y":2,"label":"keep this embedded source intact"}\n' +
      '\n';
    const formatted = formatRuneSource(source, 20);
    expect(formatted.startsWith('@Data\nvalue = {\n    "label": ')).toBe(true);
    expect(formatted).toContain('This single string is deliberately longer than the line width');
    expect(formatted).toContain('    data = {\n        "x": 1,');
    expect(formatted).toContain(
      '    call update {"jump":true,"notice":"keep command argument spacing"}\n',
    );
    expect(formatted.split('@Raw')[1]).toBe(source.split('@Raw')[1]);
    expect(formatRuneSource(formatted, 20)).toBe(formatted);
  });

  it('wraps arrays of objects in key order while keeping scalar arrays inline', () => {
    const source =
      '@TV/game\n' +
      'modes = [{"id":"tank","label":"TANK","bounds":{"origin":[1,2]}},{"id":"friends"}]\n' +
      'names = ["alpha","beta","gamma","delta","epsilon","zeta","eta","theta"]\n';
    const formatted = formatRuneSource(source, 40);
    expect(
      formatted.startsWith(
        '@TV/game\nmodes = [\n    {\n        "id": "tank",\n        "label": "TANK",',
      ),
    ).toBe(true);
    expect(formatted).toContain('    },\n    {"id":"friends"}\n]\n');
    expect(formatted).toContain('names = ["alpha","beta"');
    expect(formatRuneSource(formatted, 40)).toBe(formatted);
  });

  it('wraps long @Palette and @Logic animation exports to <= 100 chars via rune.format', () => {
    const raw =
      '@Palette/knight\n' +
      'colors = {"a":"#3f5277", "b":"#748eb8", "c":"#39e9ee", "d":"#d4af37", "e":"#262d3d", "f":"#e7eefb", "g":"#ff3b7f", "h":"#8a4fff"}\n' +
      '\n' +
      '@Logic/knight_anim\n' +
      'state:\n' +
      '    anim_frames = [{"model":"knight_f1","label":"Idle","x":0,"y":0,"z":0,"angle":0,"pitch":0,"scale":1,"dissolve":0},{"model":"knight_f2","label":"Slash","x":0,"y":0,"z":0.2,"angle":20,"pitch":0,"scale":1,"dissolve":0}]\n' +
      '    actor = {"x":0,"y":0,"z":0,"angle":0,"pitch":0,"scale":1,"dissolve":0,"model":"knight_f1"}\n';
    const formatted = evaluateCoreExpression(parseCoreExpression('rune.format(src, 100)'), { src: raw }) as string;
    const lines = formatted.trimEnd().split('\n');
    expect(Math.max(...lines.map(l => l.length))).toBeLessThanOrEqual(100);
    expect(formatted).toContain('colors = {\n');
    expect(formatted).toContain('    anim_frames = [\n');
    expect(formatted).toContain('    actor = {\n');
    expect(formatRuneSource(formatted, 100)).toBe(formatted);
  });
});

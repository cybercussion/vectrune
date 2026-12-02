import { describe, it, expect } from 'vitest';
import rows from '../../../tests/conformance/comparisons.json';
import { evaluateExpression } from '../src/expression';
import { parseCoreExpression, evaluateCoreExpression } from '../src/core_expression';

const paths: Record<string, (source: string, context: any) => unknown> = {
  web: (source, context) => evaluateExpression(source, context),
  web_core: (source, context) => evaluateCoreExpression(parseCoreExpression(source), context),
};

describe('comparison conformance', () => {
  for (const { a, b, loose } of rows as any[]) for (const path of Object.keys(paths))
    it(`== on ${path}: ${JSON.stringify(a)} and ${JSON.stringify(b)}`, () => {
      expect(paths[path]('a == b', { a, b })).toBe(loose[path]);
    });
  for (const { a, b, strict } of rows as any[]) for (const path of Object.keys(paths))
    it(`=== on ${path}: ${JSON.stringify(a)} and ${JSON.stringify(b)}`, () => {
      for (const context of [{ a, b }, { a: b, b: a }]) {
        expect(paths[path]('a === b', context)).toBe(strict);
        expect(paths[path]('a !== b', context)).toBe(!strict);
      }
    });
});

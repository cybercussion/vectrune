import { describe, expect, it } from 'vitest';
import { evaluateCoreExpression, parseCoreExpression } from '../src/core_expression';
import { interpolate } from '../src/interpolation';
import { drawPixel3DView, getLastPixel3DScene, pickPixel3DPrimitive, raycastPixel3DScene, type Pixel3DScene } from '../src/pixel3d_view';

describe('Generic Rune-Web editor primitives', () => {
  it('supports generic string, collection, JSON, and numeric stdlib expressions', () => {
    const ev = (expr: string, scope: Record<string, unknown> = {}) =>
      evaluateCoreExpression(parseCoreExpression(expr), scope);

    expect(ev('round_to(1.23456, 2)')).toBe(1.23);
    expect(ev('to_number("4.5", 0)')).toBe(4.5);
    expect(ev('to_number("nope", 7)')).toBe(7);
    expect(ev('json.try_parse("{\\"a\\":1}").a')).toBe(1);
    expect(ev('json.try_parse("bad")')).toBe(null);
    expect(ev('replace_all("a-b-c", "-", "_")')).toBe('a_b_c');
    expect(ev('regex_replace("Hello World!", "[^a-zA-Z0-9]+", "_")')).toBe('Hello_World_');
    expect(ev('regex_match("#00e5ff", "^#[0-9a-fA-F]{6}$") != null')).toBe(true);
    expect(ev('insert_at([1, 3], 1, 2)')).toEqual([1, 2, 3]);
    expect(ev('remove_at([1, 2, 3], 1)')).toEqual([1, 3]);
    expect(ev('entries({"x": 10}).length')).toBe(1);
    expect(ev('"  hi  ".trim()')).toBe('hi');
    expect(ev('"hello".startsWith("he")')).toBe(true);
    expect(ev('[1, 2].concat([3, 4])')).toEqual([1, 2, 3, 4]);
    expect(ev('deep_clone({"a":[1,2]}).a[1]')).toBe(2);
    expect(typeof ev('now()')).toBe('number');
  });

  it('does not recursively interpolate literal braces inside non-i18n state strings', () => {
    const code = '@Palette/hero\ncolors = {"c":"#00e5ff"}\nblocks:\n    {"from":[0,0,0],"size":[2,2,2],"color":"c"}';
    expect(interpolate('{code}', { code })).toBe(code);
    // I18N values still expand nested placeholders.
    expect(interpolate('{i18n.Greeting.msg}', { version: '1.0', i18n: { Greeting: { msg: 'Hi {version}' } } })).toBe('Hi 1.0');
  });

  it('stores scenes via generic drawPixel3DView and ray-picks primitives analytically', () => {
    const scene: Pixel3DScene = {
      width: 320,
      height: 200,
      camera: { yaw: -135, pitch: -20, zoom: 4, target_z: 0.5 },
      grid: true,
      axes: true,
      glow: true,
      models: [
        {
          unit: 0.25,
          x: 0,
          y: 0,
          z: 0,
          selected_id: 7,
          primitives: [
            { id: 7, kind: 'box', from: [-2, -2, 0], size: [4, 4, 4], color: '#00e5ff', emissive: true },
          ],
        },
      ],
    };
    drawPixel3DView('preview', scene);
    expect(getLastPixel3DScene('preview')).toBe(scene);
    expect(pickPixel3DPrimitive(scene, 160, 100)).toBe(7);

    const hiResScene: Pixel3DScene = { ...scene, width: 1280, height: 800 };
    expect(pickPixel3DPrimitive(hiResScene, 640, 400)).toBe(7);

    const faceHit = raycastPixel3DScene(hiResScene, 640, 400);
    expect(faceHit.id).toBe(7);
    expect(faceHit.hit_floor).toBe(false);
    expect(Math.abs(faceHit.face[0]) + Math.abs(faceHit.face[1]) + Math.abs(faceHit.face[2])).toBe(1);

    const floorHit = raycastPixel3DScene(hiResScene, 200, 680);
    expect(floorHit.id).toBe(null);
    expect(floorHit.hit_floor).toBe(true);
    expect(floorHit.face).toEqual([0, 0, 1]);
  });
});

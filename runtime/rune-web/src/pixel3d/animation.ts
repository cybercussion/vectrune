import { fastCos, fastSin } from './math';
import type { Thing3D } from './raycaster';

export type AnimationMode3D = 'loop' | 'pingpong' | 'once';

export interface AnimationKeyframe3D {
  model?: string;
  sprite?: string;
  label?: string;
  x?: number;
  y?: number;
  z?: number;
  angle?: number;
  pitch?: number;
  scale?: number;
  dissolve?: number;
}

export type AnimationFrame3D = string | AnimationKeyframe3D;

export interface AnimationClip3D {
  frames: AnimationFrame3D[];
  fps: number;
  mode?: AnimationMode3D;
  interpolate?: boolean;
}

export interface SampledPose3D {
  frameIndex: number;
  model?: string;
  sprite?: string;
  x: number;
  y: number;
  z: number;
  angle: number;
  pitch: number;
  scale: number;
  dissolve: number;
}

function normalizeFrame(frame: AnimationFrame3D, fallbackKind?: 'model' | 'sprite'): Required<Omit<AnimationKeyframe3D, 'model' | 'sprite' | 'label'>> & {
  model?: string;
  sprite?: string;
} {
  if (typeof frame === 'string') {
    return {
      model: fallbackKind === 'sprite' ? undefined : frame,
      sprite: fallbackKind === 'sprite' ? frame : undefined,
      x: 0,
      y: 0,
      z: 0,
      angle: 0,
      pitch: 0,
      scale: 1,
      dissolve: 0,
    };
  }
  return {
    model: frame.model,
    sprite: frame.sprite,
    x: frame.x ?? 0,
    y: frame.y ?? 0,
    z: frame.z ?? 0,
    angle: frame.angle ?? 0,
    pitch: frame.pitch ?? 0,
    scale: frame.scale ?? 1,
    dissolve: frame.dissolve ?? 0,
  };
}

export function sampleAnimation3D(
  clip: AnimationClip3D,
  elapsedSeconds: number,
  fallbackKind?: 'model' | 'sprite'
): SampledPose3D {
  const count = clip.frames.length;
  if (count === 0) {
    return { frameIndex: 0, x: 0, y: 0, z: 0, angle: 0, pitch: 0, scale: 1, dissolve: 0 };
  }
  if (count === 1) {
    const f = normalizeFrame(clip.frames[0], fallbackKind);
    return {
      frameIndex: 0,
      model: f.model,
      sprite: f.sprite,
      x: f.x,
      y: f.y,
      z: f.z,
      angle: f.angle,
      pitch: f.pitch,
      scale: f.scale,
      dissolve: f.dissolve,
    };
  }

  const fps = Number.isFinite(clip.fps) && clip.fps > 0 ? Math.min(60, clip.fps) : 8;
  const raw = Math.max(0, Number.isFinite(elapsedSeconds) ? elapsedSeconds : 0) * fps;
  const mode = clip.mode ?? 'loop';

  let idxA = 0;
  let idxB = 0;
  let t = 0;

  if (mode === 'once') {
    const clamped = Math.min(raw, count - 1);
    idxA = Math.floor(clamped);
    idxB = Math.min(count - 1, idxA + 1);
    t = clamped - idxA;
  } else if (mode === 'pingpong') {
    const span = (count - 1) * 2;
    const pos = raw % span;
    const folded = pos <= count - 1 ? pos : span - pos;
    const lo = Math.floor(folded);
    if (pos <= count - 1) {
      idxA = lo;
      idxB = Math.min(count - 1, lo + 1);
      t = folded - lo;
    } else {
      const hi = Math.min(count - 1, Math.ceil(folded));
      t = hi - folded;
      idxA = hi;
      idxB = Math.max(0, hi - 1);
    }
  } else {
    const wrapped = raw % count;
    idxA = Math.floor(wrapped);
    idxB = (idxA + 1) % count;
    t = wrapped - idxA;
  }

  const a = normalizeFrame(clip.frames[idxA], fallbackKind);
  const b = normalizeFrame(clip.frames[idxB], fallbackKind);
  const mix = clip.interpolate ? t : 0;

  return {
    frameIndex: idxA,
    model: a.model,
    sprite: a.sprite,
    x: a.x + (b.x - a.x) * mix,
    y: a.y + (b.y - a.y) * mix,
    z: a.z + (b.z - a.z) * mix,
    angle: a.angle + (b.angle - a.angle) * mix,
    pitch: a.pitch + (b.pitch - a.pitch) * mix,
    scale: Math.max(0.05, a.scale + (b.scale - a.scale) * mix),
    dissolve: Math.min(1, Math.max(0, a.dissolve + (b.dissolve - a.dissolve) * mix)),
  };
}

export function resolveAnimatedThing(
  thing: Thing3D,
  animations: Record<string, AnimationClip3D> | undefined,
  ticks: number,
  tickRate: number
): Thing3D {
  if (!thing || thing.visible === false) return thing;

  let clip: AnimationClip3D | undefined;
  let fallbackKind: 'model' | 'sprite' | undefined;

  if (typeof thing.animation === 'string' && thing.animation.length > 0) {
    clip = animations?.[thing.animation];
    if (!clip) {
      throw new Error(`Unknown pixel-3d animation: ${thing.animation}`);
    }
  } else if (typeof thing.model === 'string' && animations?.[thing.model]) {
    clip = animations[thing.model];
    fallbackKind = 'model';
  } else if (typeof thing.sprite === 'string' && animations?.[thing.sprite]) {
    clip = animations[thing.sprite];
    fallbackKind = 'sprite';
  } else {
    return thing;
  }

  let elapsed: number;
  if (thing.anim_time !== undefined) {
    if (!Number.isFinite(thing.anim_time) || thing.anim_time < 0) {
      throw new Error('Pixel-3d anim_time must be a non-negative finite number');
    }
    elapsed = thing.anim_time;
  } else {
    const startTick = thing.anim_start ?? 0;
    const speed = thing.anim_speed ?? 1;
    if (!Number.isFinite(startTick)) {
      throw new Error('Pixel-3d anim_start must be finite');
    }
    if (!Number.isFinite(speed) || speed < 0) {
      throw new Error('Pixel-3d anim_speed must be a non-negative finite number');
    }
    elapsed = Math.max(0, (ticks - startTick) / tickRate) * speed;
  }

  const pose = sampleAnimation3D(clip, elapsed, fallbackKind);
  const baseAngle = thing.angle ?? 0;
  const baseScale = thing.scale ?? 1;
  const cosA = fastCos(baseAngle);
  const sinA = fastSin(baseAngle);

  const resolved: Thing3D = {
    ...thing,
    x: thing.x + (pose.x * cosA - pose.y * sinA) * baseScale,
    y: thing.y + (pose.x * sinA + pose.y * cosA) * baseScale,
    z: (thing.z ?? 0) + pose.z * baseScale,
    angle: baseAngle + pose.angle,
    pitch: (thing.pitch ?? 0) + pose.pitch,
    scale: baseScale * pose.scale,
    dissolve: Math.min(1, Math.max(thing.dissolve ?? 0, pose.dissolve)),
  };

  if (pose.model) {
    resolved.model = pose.model;
    delete resolved.sprite;
  } else if (pose.sprite) {
    resolved.sprite = pose.sprite;
    delete resolved.model;
  }

  return resolved;
}

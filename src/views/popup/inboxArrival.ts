export const arrivalTiming = { appear: 220, first: 1000, second: 616, fly: 750, land: 640 };
const motion = { firstHeight: 52, secondHeight: 32, secondDuration: 880, squash: .07, hook: 84 };
const flightScaling = { referenceDistance: 680, msPerPoint: .65, maxMs: 1300, maxUpwardControlOffset: 420 };
export interface ArrivalPoint { x: number; y: number }
export type ArrivalStyle = "window" | "peek" | "flyOut" | "inPlace";
export interface ArrivalGeometry { origin: ArrivalPoint; target: ArrivalPoint; flyMs?: number; style?: ArrivalStyle }
export interface ArrivalFrame extends ArrivalPoint {
  scale: number; stretchX: number; stretchY: number; opacity: number; angle: number; morph: number; plateOpacity: number; haloOpacity: number; done: boolean;
  directScale?: boolean;
  ringOpacity?: number; ringScale?: number; ringX?: number; ringY?: number; ringSize?: number;
}
const clamp = (n: number) => Math.max(0, Math.min(1, n));
const ease = (n: number) => { const t = clamp(n); return t * t * t * (t * (t * 6 - 15) + 10); };
const mix = (a: number, b: number, t: number) => a + (b - a) * t;
const flightAt = arrivalTiming.appear + arrivalTiming.first + arrivalTiming.second;
const coveredFadeMs = 180;

function shape(points: readonly (readonly [number, number])[], at: number) {
  if (at <= points[0][0]) return points[0][1];
  if (at >= points[points.length - 1][0]) return points[points.length - 1][1];
  let i = 0; while (points[i + 1][0] < at) i++;
  const a = points[i], b = points[i + 1], dt = b[0] - a[0], t = (at - a[0]) / dt;
  const slope = (j: number) => j === 0 || j === points.length - 1 ? 0 : (points[j + 1][1] - points[j - 1][1]) / (points[j + 1][0] - points[j - 1][0]);
  return (2*t*t*t-3*t*t+1)*a[1] + (t*t*t-2*t*t+t)*dt*slope(i) + (-2*t*t*t+3*t*t)*b[1] + (t*t*t-t*t)*dt*slope(i+1);
}
function contact(p: number, startVelocity: number, endVelocity: number, duration: number) {
  return (p*p*p-2*p*p+p)*duration*startVelocity + (p*p*p-p*p)*duration*endVelocity;
}
function hop(t: number, height: number, second: boolean) {
  const start = second ? 0 : .06, end = second ? .90 : .92, air = end - start;
  const velocity = 4 * height / air;
  if (t < start) return contact(t / start, 0, -velocity, start);
  if (t <= end) { const p = (t - start) / air; return -4 * height * p * (1 - p); }
  const nextVelocity = -4 * motion.secondHeight / .90 * arrivalTiming.first / motion.secondDuration;
  return contact((t - end) / (1 - end), velocity, nextVelocity, 1 - end);
}

export function flightDuration(origin: ArrivalPoint, target: ArrivalPoint): number {
  const distance = Math.hypot(target.x - origin.x, target.y - origin.y);
  if (!Number.isFinite(distance) || distance <= flightScaling.referenceDistance) return arrivalTiming.fly;
  return Math.min(
    flightScaling.maxMs,
    Math.round(arrivalTiming.fly + (distance - flightScaling.referenceDistance) * flightScaling.msPerPoint),
  );
}

function flightPath(origin: ArrivalPoint, target: ArrivalPoint, flyMs: number, adapted: boolean) {
  const p = arrivalTiming.second / motion.secondDuration / .90;
  const start = { x: origin.x, y: origin.y - 4 * motion.secondHeight * p * (1 - p) };
  const vy = 4 * motion.secondHeight * (2 * p - 1) / (.90 * motion.secondDuration);
  // Descend vertically, curl around the bottom of the hook, then sweep toward the live dot.
  const q = .32, u = 1 - q;
  // For downward desktop overlay flights, approach from above so the
  // badge does not overshoot or clip against the bottom screen edge before its fade begins.
  const c2Y = adapted && target.y > start.y + motion.hook
    ? mix(target.y, start.y, .35)
    : target.y + Math.min(24, motion.hook * .2);
  const c2 = { x: mix(target.x, start.x, .7), y: c2Y };
  const c1 = { x: start.x, y: (start.y + motion.hook - u ** 3 * start.y - 3*u*q*q*c2.y - q ** 3 * target.y) / (3*u*u*q) };
  // Lower sidebar rows must still begin with downward motion rather than reversing the hook,
  // while tall climbs on adapted desktop flights cap the downward overshoot without altering iOS parity.
  c1.y = Math.max(c1.y, start.y + motion.hook);
  if (adapted) c1.y = Math.min(c1.y, start.y + flightScaling.maxUpwardControlOffset);
  const dy = 3 * (c1.y - start.y), ddy = 6 * (c2.y - 2*c1.y + start.y);
  const rate = vy * flyMs / dy;
  const incomingAcceleration = 8 * motion.secondHeight / (.90 ** 2 * motion.secondDuration ** 2);
  const acceleration = Math.max(0, Math.min(1.2, (incomingAcceleration * flyMs ** 2 - ddy * rate ** 2) / dy));
  return { start, c1, c2, rate, acceleration };
}

export const inPlaceTiming = { appear: arrivalTiming.appear, first: arrivalTiming.first, second: motion.secondDuration, settle: 420, total: 2520 };
const easeOut = (n: number) => { const t = clamp(n); return 1 - (1 - t) ** 3; };

// Finish at rest, either from a standing start or directly out of the first hop.
function singleHop(t: number, height: number, start = .06, end = .92) {
  const air = end - start, velocity = 4 * height / air;
  if (t < start) return contact(t / start, 0, -velocity, start);
  if (t <= end) { const p = (t - start) / air; return -4 * height * p * (1 - p); }
  return contact((t - end) / (1 - end), velocity, 0, 1 - end);
}

function initialFrame(origin: ArrivalPoint): ArrivalFrame {
  return { ...origin, scale: 1, stretchX: 1, stretchY: 1, opacity: 1, angle: 0, morph: 0, plateOpacity: 1, haloOpacity: 1, done: false };
}

export function flyOutDuration(origin: ArrivalPoint, target: ArrivalPoint): number {
  const d = Math.hypot(target.x - origin.x, target.y - origin.y);
  if (!Number.isFinite(d) || d <= 520) return 640;
  return Math.min(1050, Math.round(640 + (d - 520) * .34));
}

function flyOutFrame(elapsed: number, origin: ArrivalPoint, target: ArrivalPoint, flyMs = flyOutDuration(origin, target)): ArrivalFrame {
  // Share the entire double hop and adapted flight path, including the takeoff derivatives.
  const frame = windowFrame(elapsed, { origin, target, flyMs });
  frame.directScale = true;
  if (elapsed < flightAt) return frame;
  const progress = clamp((elapsed - flightAt) / flyMs);
  const dx = target.x - origin.x;
  frame.scale = mix(1, .68, easeOut(progress));
  frame.opacity = 1 - ease((progress - .62) / .38);
  frame.haloOpacity = 1 - progress * .6;
  frame.angle = Math.abs(dx) > 1 ? Math.sign(dx) * 10 * Math.sin(Math.PI * progress) : 0;
  return frame;
}

function inPlaceFrame(elapsed: number, origin: ArrivalPoint): ArrivalFrame {
  const { appear, first, second, settle, total } = inPlaceTiming;
  const secondAt = appear + first, settleAt = secondAt + second;
  if (elapsed < secondAt) {
    const frame = windowFrame(elapsed, { origin, target: origin });
    frame.directScale = true;
    return frame;
  }
  const frame = initialFrame(origin);
  frame.directScale = true;
  if (elapsed < settleAt) {
    const t = (elapsed - secondAt) / second;
    frame.y += singleHop(t, motion.secondHeight, 0, .90);
    frame.stretchY = shape([[0,1],[.17,1+motion.squash*.72*.3],[.34,1],[.88,1],[.95,.95],[1,1]], t);
    frame.stretchX = 1 / frame.stretchY;
    return frame;
  }
  const p = clamp((elapsed - settleAt) / settle), ep = ease(p);
  frame.scale = mix(1, .72, ep);
  frame.opacity = 1 - ep;
  frame.haloOpacity = 1 - ep;
  frame.ringX = origin.x;
  frame.ringY = origin.y;
  frame.ringSize = 68;
  frame.ringScale = mix(.75, 1.95, easeOut(p));
  frame.ringOpacity = Math.sin(Math.PI * p) * .9;
  frame.done = elapsed >= total;
  return frame;
}

export function arrivalFrame(elapsed: number, geometry: ArrivalGeometry): ArrivalFrame {
  if (geometry.style === "flyOut") return flyOutFrame(elapsed, geometry.origin, geometry.target, geometry.flyMs);
  if (geometry.style === "inPlace") return inPlaceFrame(elapsed, geometry.origin);
  return windowFrame(elapsed, geometry);
}

function windowFrame(elapsed: number, { origin, target, flyMs }: ArrivalGeometry): ArrivalFrame {
  const frame = initialFrame(origin);
  if (elapsed < arrivalTiming.appear) {
    const t = ease(elapsed / arrivalTiming.appear);
    frame.scale = mix(.78, 1, t); frame.opacity = t; frame.y += mix(13, 0, t);
    return frame;
  }
  if (elapsed < flightAt) {
    const second = elapsed >= arrivalTiming.appear + arrivalTiming.first;
    const duration = second ? motion.secondDuration : arrivalTiming.first;
    const t = (elapsed - arrivalTiming.appear - (second ? arrivalTiming.first : 0)) / duration;
    const squash = motion.squash * (second ? .72 : 1);
    frame.y += hop(t, second ? motion.secondHeight : motion.firstHeight, second);
    frame.stretchY = second
      ? 1 + squash * .3 * Math.sin(Math.PI * clamp(t / .34)) ** 2
      : shape([[0,1],[.03,1-squash*.6],[.08,1+squash*.3],[.28,1],[.50,1],[.86,1+squash*.15],[.96,1-squash],[1,1]], t);
    frame.stretchX = 1 / frame.stretchY;
    return frame;
  }
  const adapted = flyMs !== undefined && Number.isFinite(flyMs) && flyMs > 0;
  const duration = adapted ? flyMs : arrivalTiming.fly;
  const progress = clamp((elapsed - flightAt) / duration);
  const { start, c1, c2, rate: a, acceleration: b } = flightPath(origin, target, duration, adapted);
  // Carry the falling velocity and acceleration into flight without a stop or lateral snap.
  const t = progress === 1 ? 1 : a*progress + b/2*progress**2 + (10-6*a-1.5*b)*progress**3 + (-15+8*a+1.5*b)*progress**4 + (6-3*a-.5*b)*progress**5, u = 1 - t;
  frame.x = u ** 3 * start.x + 3 * u * u * t * c1.x + 3 * u * t * t * c2.x + t ** 3 * target.x;
  frame.y = u ** 3 * start.y + 3 * u * u * t * c1.y + 3 * u * t * t * c2.y + t ** 3 * target.y;
  // The Lucide circle has a 20-unit diameter in its 24-unit viewBox.
  frame.scale = mix(1, 10 / (88 * 20 / 24), ease(t));
  frame.angle = -8 * Math.sin(Math.PI * ease(progress));
  frame.morph = ease((progress - .32) / .6);
  frame.plateOpacity = 1 - ease((progress - .4) / .45);
  frame.haloOpacity = 1 - ease(progress / .6);
  frame.done = progress === 1;
  return frame;
}

export type ArrivalEnd = "landed" | "cancelled" | "unavailable";
// Each request owns its epoch. Sharing a frame callback does not serialize arrivals.
export function arrivalAnimator(options: {
  measure: (id: string) => ArrivalGeometry | null;
  takeoff?: (id: string) => void;
  covered?: (id: string) => Promise<boolean>;
  paint: (id: string, frame: ArrivalFrame, fade: number) => void;
  settle: (id: string, reason: ArrivalEnd) => void;
  now?: () => number;
  schedule?: (callback: FrameRequestCallback) => number;
  cancel?: (frame: number) => void;
}) {
  const epochs = new Map<string, { start: number; tookOff?: boolean; covered?: boolean; flyMs?: number }>();
  const schedule = options.schedule ?? requestAnimationFrame;
  const cancel = options.cancel ?? cancelAnimationFrame;
  let frame: number | null = null;
  function finish(id: string, reason: ArrivalEnd) {
    if (!epochs.delete(id)) return;
    options.settle(id, reason);
    if (!epochs.size && frame !== null) { cancel(frame); frame = null; }
  }
  function tick(now: number) {
    frame = null;
    for (const [id, epoch] of [...epochs]) {
      if (!epochs.has(id)) continue;
      const geometry = options.measure(id);
      if (!geometry) { finish(id, "unavailable"); continue; }
      const elapsed = now - epoch.start;
      if (geometry.style === "inPlace") {
        const state = arrivalFrame(elapsed, geometry);
        options.paint(id, state, 0);
        if (state.done) finish(id, "landed");
        continue;
      }
      if (geometry.style === "peek" && elapsed >= flightAt && !epoch.tookOff) {
        epoch.tookOff = true;
        options.takeoff?.(id);
      }
      const windowLanding = (geometry.style ?? "window") === "window";
      const candidate = geometry.flyMs ?? (geometry.style === "flyOut" ? flyOutDuration(geometry.origin, geometry.target) : undefined);
      // Lock the flight duration once takeoff starts so mid-flight retargeting stays monotonic.
      const flyMs = elapsed >= flightAt ? (epoch.flyMs ??= candidate) : candidate;
      const remaining = flightAt + (flyMs ?? arrivalTiming.fly) - elapsed;
      // Ask once, slightly ahead of the fade. Native hit testing never blocks a frame.
      if (windowLanding && options.covered && epoch.covered === undefined && remaining <= coveredFadeMs + 60 && remaining > 0) {
        epoch.covered = false;
        void options.covered(id).then(covered => { epoch.covered = covered; });
      }
      const state = arrivalFrame(elapsed, { ...geometry, flyMs });
      options.paint(id, state, windowLanding && epoch.covered ? ease(1 - remaining / coveredFadeMs) : 0);
      if (state.done) finish(id, "landed");
    }
    if (epochs.size) frame = schedule(tick);
  }
  return {
    play(id: string) {
      if (epochs.has(id)) return;
      epochs.set(id, { start: (options.now ?? (() => performance.now()))() });
      if (frame === null) frame = schedule(tick);
    },
    cancel: (id: string) => finish(id, "cancelled"),
    clear() { for (const id of [...epochs.keys()]) finish(id, "cancelled"); },
  };
}

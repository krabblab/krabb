/**
 * Renders the hero K in a worker, on the canvas the page hands over, so creating the WebGL
 * context, compiling the shaders and every frame stay off the main thread: the flat mark's
 * drawing never stalls while the 3D one gets ready.
 *
 * The K is ray marched from one signed distance field: the stem and the two arms of the mark
 * are joined with a smooth minimum, so the K reads as one moulded piece, and its thickness is
 * a number the intro can grow from zero. At zero thickness, facing the viewer, it matches the
 * flat SVG pixel for pixel, so the swap from the drawn mark is invisible.
 */
import type { FromPage, FromWorker } from './messages.ts';

const vertexShader = `#version 300 es
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 4.0 - 1.0;
    gl_Position = vec4(corner, 0.0, 1.0);
}`;

const fragmentShader = `#version 300 es
precision highp float;
uniform vec2 size;
uniform mat3 turn;
uniform float depth;
uniform float shade;
uniform float sweep;
uniform float pixel;
uniform float fillet;
uniform float pinch;
out vec4 color;

const vec2 center = vec2(105.0, 100.0);
const vec2 joint = vec2(78.0, 100.0);
const float away = 343.4;
const vec3 base = vec3(1.0, 0.435, 0.173);

float segment(vec2 p, vec2 a, vec2 b, float r) {
    vec2 pa = p - a;
    vec2 ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    return length(pa - ba * h) - r;
}

// P seen from an arm turned by ANGLE around the joint, which turns the arm itself by ANGLE.
vec2 arm(vec2 p, float angle) {
    float c = cos(angle);
    float s = sin(angle);
    vec2 d = p - joint;
    return joint + vec2(c * d.x + s * d.y, c * d.y - s * d.x);
}

// A smooth minimum fills the corner where the arms meet the stem with a fillet.
float blend(float a, float b, float k) {
    float h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * k * 0.25;
}

float mark(vec2 p) {
    p += center;
    float stem = segment(p, vec2(55.0, 43.0), vec2(55.0, 157.0), 15.0);
    vec2 u = arm(p, -pinch);
    vec2 l = arm(p, pinch);
    float upper = min(segment(u, vec2(78.0, 100.0), vec2(136.0, 42.0), 13.0), segment(u, vec2(136.0, 42.0), vec2(160.0, 70.0), 13.0));
    float lower = min(segment(l, vec2(78.0, 100.0), vec2(136.0, 158.0), 13.0), segment(l, vec2(136.0, 158.0), vec2(160.0, 130.0), 13.0));
    return blend(stem, min(upper, lower), max(fillet, 0.001));
}

// The mark extruded to DEPTH on each side, its edges rounded; its outline at z = 0 is exact.
float solid(vec3 p) {
    float edge = min(6.0, depth);
    vec2 w = vec2(mark(p.xy) + edge, abs(p.z) - depth + edge);
    return min(max(w.x, w.y), 0.0) + length(max(w, 0.0)) - edge;
}

vec3 normal(vec3 p) {
    const vec2 e = vec2(0.04, -0.04);
    return normalize(e.xyy * solid(p + e.xyy) + e.yyx * solid(p + e.yyx) + e.yxy * solid(p + e.yxy) + e.xxx * solid(p + e.xxx));
}

void main() {
    vec2 uv = gl_FragCoord.xy / size;
    vec3 eye = vec3(0.0, 0.0, away);
    vec3 target = vec3(-85.0 + uv.x * 170.0, 92.0 - uv.y * 184.0, 0.0);
    vec3 ray = normalize(target - eye);

    // Into the K's own frame, so it turns instead of the camera (v * M is the transpose).
    vec3 origin = eye * turn;
    vec3 heading = ray * turn;

    // Clip the ray to the K's box first: most of the canvas is empty and costs nothing. It is
    // taller than the mark at rest, so an open arm still fits.
    vec3 box = vec3(70.5, 81.0, depth + 1.0);
    vec3 inverse = 1.0 / heading;
    vec3 near = (vec3(2.5, 0.0, 0.0) - box - origin) * inverse;
    vec3 far = (vec3(2.5, 0.0, 0.0) + box - origin) * inverse;
    vec3 low = min(near, far);
    vec3 high = max(near, far);
    float enter = max(max(low.x, low.y), low.z);
    float leave = min(min(high.x, high.y), high.z);

    if (enter > leave) {
        color = vec4(0.0);
        return;
    }

    float t = enter;
    float closest = 1e5;
    float nearest = t;
    bool hit = false;

    for (int i = 0; i < 64; i++) {
        float d = solid(origin + heading * t);

        if (d < closest) {
            closest = d;
            nearest = t;
        }

        if (d < 0.01) {
            hit = true;
            break;
        }

        t += d;

        if (t > leave) {
            break;
        }
    }

    // Edge pixels the ray just missed take partial cover, which antialiases the outline.
    float cover = hit ? 1.0 : 1.0 - smoothstep(0.0, pixel, closest);

    if (cover <= 0.0) {
        color = vec4(0.0);
        return;
    }

    vec3 p = origin + heading * (hit ? t : nearest);
    vec3 n = turn * normal(p);
    vec3 view = -ray;
    // y points down, as in the SVG, so the light comes from the top left.
    vec3 light = normalize(vec3(-0.5, -0.6, 0.65));

    // Lit so the face toward the viewer keeps the exact brand coral.
    float diffuse = max(dot(n, light), 0.0) / light.z;
    float shine = pow(max(dot(n, normalize(light + view)), 0.0), 48.0);
    float rim = pow(1.0 - max(dot(n, view), 0.0), 3.0);
    vec3 lit = base * (0.42 + 0.58 * diffuse) + vec3(shine * 0.35) + vec3(1.0, 0.75, 0.6) * rim * 0.3;
    vec3 tone = mix(base, lit, shade);

    // A band of light crosses the flat mark before it grows its depth.
    float across = (p.x + 85.0) / 170.0 + (92.0 - p.y) / 184.0 * 0.35;
    tone += vec3(1.0, 0.62, 0.42) * exp(-pow((across - sweep) / 0.1, 2.0)) * 0.55;

    color = vec4(min(tone, vec3(1.0)) * cover, cover);
}`;

const fullDepth = 17;
const flatDepth = 0.5;

// The fillet where the arms meet the stem grows with the depth, so the first frame keeps the
// flat mark's sharp inner corners and the swap stays invisible.
const fullFillet = 12;

// The intro, in milliseconds: a quick light sweep, then the growth into 3D, overlapping.
const sweepTime = 450;
const growStart = 250;
const growTime = 700;

// The arms' pinch at the flat marks' tempo, though it starts once the K has grown rather than in
// step with them: the fraction of the beat and the lower arm's angle in degrees there, as the
// CSS keyframes have it. The upper arm mirrors the lower one.
const beat = 4000;
const pinchKeys: [number, number][] = [[0, 0], [0.78, 0], [0.86, 9], [0.92, -2], [1, 0]];

/** The lower arm's angle in radians AFTER milliseconds into the pinch, which starts at rest. */
function pinchAt(after: number): number {
    if (after <= 0) {
        return 0;
    }

    const at = (after % beat) / beat;
    const index = pinchKeys.findIndex(([key]) => key > at);
    const [fromAt, from] = pinchKeys[index - 1] ?? [0, 0];
    const [toAt, to] = pinchKeys[index] ?? [1, 0];
    const x = (at - fromAt) / (toAt - fromAt);
    const smooth = x * x * (3 - 2 * x);

    return ((from + (to - from) * smooth) * Math.PI) / 180;
}

const ease = (x: number): number => (x < 0.5 ? 4 * x * x * x : 1 - (-2 * x + 2) ** 3 / 2);
const clamp = (x: number): number => Math.min(1, Math.max(0, x));
// Dedicated workers without animation frames fall back to a 60 Hz timer.
const nextFrame = (callback: (time: number) => void): number => (typeof requestAnimationFrame === 'function'
    ? requestAnimationFrame(callback)
    : setTimeout(() => callback(performance.now()), 16) as unknown as number);

const frameAfter = (): Promise<number> => new Promise((resolve) => nextFrame(resolve));

/** The K's rotation about X then Y, column-major; the shader also uses its transpose. */
function turnMatrix(pitch: number, yaw: number): Float32Array {
    const cx = Math.cos(pitch);
    const sx = Math.sin(pitch);
    const cy = Math.cos(yaw);
    const sy = Math.sin(yaw);

    return new Float32Array([
        cy, sx * sy, -cx * sy,
        0, cx, sx,
        sy, -sx * cy, cx * cy,
    ]);
}

function shader(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader {
    const compiled = gl.createShader(type);

    if (!compiled) {
        throw new Error('k3d: no shader');
    }

    gl.shaderSource(compiled, source);
    gl.compileShader(compiled);

    return compiled;
}

/** Links the program, waiting a frame at a time where the driver compiles in parallel. */
async function program(gl: WebGL2RenderingContext): Promise<WebGLProgram> {
    const parallel = gl.getExtension('KHR_parallel_shader_compile');
    const linked = gl.createProgram();

    gl.attachShader(linked, shader(gl, gl.VERTEX_SHADER, vertexShader));
    gl.attachShader(linked, shader(gl, gl.FRAGMENT_SHADER, fragmentShader));
    gl.linkProgram(linked);

    while (parallel && !gl.getProgramParameter(linked, parallel.COMPLETION_STATUS_KHR)) {
        await frameAfter();
    }

    if (!gl.getProgramParameter(linked, gl.LINK_STATUS)) {
        throw new Error(gl.getProgramInfoLog(linked) ?? 'k3d: link failed');
    }

    return linked;
}

// The project types against the DOM, so the worker scope is described here by what it uses.
interface WorkerScope {
    postMessage(message: FromWorker): void;
    addEventListener(type: 'message', listener: (event: MessageEvent<FromPage>) => void): void;
}

const scope = self as unknown as WorkerScope;

let gl: WebGL2RenderingContext | null = null;
let canvas: OffscreenCanvas | null = null;
let shaders: WebGLProgram | null = null;
const uniforms = new Map<string, WebGLUniformLocation | null>();

let targetYaw = 0;
let targetPitch = 0;
let scrolled = 0;
let yaw = 0;
let pitch = 0;
let frame = 0;
let running = true;
let started = 0;

const uniform = (name: string): WebGLUniformLocation | null => {
    if (!uniforms.has(name) && gl && shaders) {
        uniforms.set(name, gl.getUniformLocation(shaders, name));
    }

    return uniforms.get(name) ?? null;
};

const place = (width: number, height: number): void => {
    if (!gl || !canvas || width === 0 || height === 0) {
        return;
    }

    canvas.width = width;
    canvas.height = height;
    gl.viewport(0, 0, width, height);
    gl.uniform2f(uniform('size'), width, height);
    gl.uniform1f(uniform('pixel'), 184 / height);
};

/** Renders the K ELAPSED milliseconds into its intro; zero is the flat mark itself. */
const render = (time: number, elapsed: number): void => {
    if (!gl) {
        return;
    }

    const grown = ease(clamp((elapsed - growStart) / growTime));
    const sweep = -0.3 + 1.8 * ease(clamp(elapsed / sweepTime));

    // While it grows, the K turns to show its new depth, then settles where the pointer is.
    const reveal = Math.sin(grown * Math.PI) * 0.45;
    const sway = Math.sin(time / 2600) * 0.12 * grown;
    const scroll = Math.min(1, scrolled / 600) * 0.35 * grown;

    yaw += (targetYaw * grown + sway - yaw) * 0.08;
    pitch += (targetPitch * grown + scroll - pitch) * 0.08;

    gl.uniform1f(uniform('depth'), flatDepth + (fullDepth - flatDepth) * grown);
    gl.uniform1f(uniform('shade'), grown);
    gl.uniform1f(uniform('fillet'), fullFillet * grown);
    gl.uniform1f(uniform('pinch'), pinchAt(elapsed - growStart - growTime));
    gl.uniform1f(uniform('sweep'), elapsed > 0 && elapsed < sweepTime ? sweep : -1);
    gl.uniformMatrix3fv(uniform('turn'), false, turnMatrix(pitch - reveal * 0.35, yaw - reveal));
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
};

const draw = (time: number): void => {
    frame = 0;
    render(time, time - started);
    schedule();
};

function schedule(): void {
    if (started && running && frame === 0) {
        frame = nextFrame(draw);
    }
}

async function init(offscreen: OffscreenCanvas, width: number, height: number): Promise<void> {
    canvas = offscreen;
    gl = offscreen.getContext('webgl2', { alpha: true, antialias: false, premultipliedAlpha: true });

    if (!gl) {
        throw new Error('k3d: no webgl2');
    }

    offscreen.addEventListener('webglcontextlost', () => scope.postMessage({ type: 'failed' }));
    shaders = await program(gl);
    gl.useProgram(shaders);
    gl.bindVertexArray(gl.createVertexArray());

    // The warm-up frame is the flat mark: it pays the GPU's one-time costs, and it is already
    // on the canvas when the page reveals it in place of the SVG.
    place(width, height);
    render(0, 0);
    await frameAfter();
    scope.postMessage({ type: 'ready' });
}

scope.addEventListener('message', (event) => {
    const message = event.data;

    switch (message.type) {
        case 'init':
            init(message.canvas, message.width, message.height)
                .catch(() => scope.postMessage({ type: 'failed' }));
            break;

        case 'start':
            started = performance.now();
            schedule();
            break;

        case 'size':
            place(message.width, message.height);
            break;

        case 'pointer':
            targetYaw = message.yaw;
            targetPitch = message.pitch;
            break;

        case 'scroll':
            scrolled = message.y;
            break;

        case 'run':
            running = message.on;
            schedule();
            break;
    }
});

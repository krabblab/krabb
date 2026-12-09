/**
 * A hand-written WebGL2 renderer for the hero K: one shader pair, one mesh, one light setup.
 * It draws over the flat SVG's exact box and falls back to the SVG on any failure.
 */

const vertexShader = `#version 300 es
layout(location = 0) in vec3 position;
layout(location = 1) in vec3 normal;
uniform mat4 projection;
uniform mat4 model;
out vec3 surface;
out vec3 facing;
void main() {
    vec4 world = model * vec4(position / 256.0, 1.0);
    surface = normalize(mat3(model) * normal);
    facing = normalize(-world.xyz);
    gl_Position = projection * world;
}`;

const fragmentShader = `#version 300 es
precision mediump float;
in vec3 surface;
in vec3 facing;
uniform vec3 base;
uniform vec3 rim;
out vec4 color;
void main() {
    vec3 n = normalize(surface);
    vec3 light = normalize(vec3(-0.45, 0.6, 0.75));
    float diffuse = max(dot(n, light), 0.0);
    float edge = pow(1.0 - max(dot(n, facing), 0.0), 2.5);
    float shine = pow(max(dot(reflect(-light, n), facing), 0.0), 24.0);
    vec3 lit = base * (0.58 + 0.5 * diffuse) + rim * edge * 0.55 + vec3(shine * 0.18);
    color = vec4(lit, 1.0);
}`;

type Matrix = Float32Array;

const maxTilt = (15 * Math.PI) / 180;
const viewHeight = 184;
const fov = (30 * Math.PI) / 180;

function perspective(aspect: number): Matrix {
    const f = 1 / Math.tan(fov / 2);
    const near = 100;
    const far = 600;

    return new Float32Array([
        f / aspect, 0, 0, 0,
        0, f, 0, 0,
        0, 0, (far + near) / (near - far), -1,
        0, 0, (2 * far * near) / (near - far), 0,
    ]);
}

/** Rotation about X then Y, moved back so the model fills the SVG's box. */
function modelMatrix(pitch: number, yaw: number, distance: number): Matrix {
    const cx = Math.cos(pitch);
    const sx = Math.sin(pitch);
    const cy = Math.cos(yaw);
    const sy = Math.sin(yaw);

    return new Float32Array([
        cy, sx * sy, -cx * sy, 0,
        0, cx, sx, 0,
        sy, -sx * cy, cx * cy, 0,
        0, 0, -distance, 1,
    ]);
}

function compile(gl: WebGL2RenderingContext, type: number, source: string): WebGLShader {
    const shader = gl.createShader(type);

    if (!shader) {
        throw new Error('k3d: no shader');
    }

    gl.shaderSource(shader, source);
    gl.compileShader(shader);

    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
        throw new Error(gl.getShaderInfoLog(shader) ?? 'k3d: shader failed');
    }

    return shader;
}

function program(gl: WebGL2RenderingContext): WebGLProgram {
    const linked = gl.createProgram();

    gl.attachShader(linked, compile(gl, gl.VERTEX_SHADER, vertexShader));
    gl.attachShader(linked, compile(gl, gl.FRAGMENT_SHADER, fragmentShader));
    gl.linkProgram(linked);

    if (!gl.getProgramParameter(linked, gl.LINK_STATUS)) {
        throw new Error(gl.getProgramInfoLog(linked) ?? 'k3d: link failed');
    }

    return linked;
}

function upload(gl: WebGL2RenderingContext, data: ArrayBuffer): number {
    const view = new DataView(data);
    const vertices = view.getUint32(0, true);
    const count = view.getUint32(4, true);
    const stride = 12;

    gl.bindVertexArray(gl.createVertexArray());

    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Uint8Array(data, 8, vertices * stride), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.SHORT, false, stride, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.BYTE, true, stride, 8);

    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(data, 8 + vertices * stride, count), gl.STATIC_DRAW);

    return count;
}

export async function mount(host: HTMLElement): Promise<void> {
    const flat = host.querySelector('svg');
    const response = await fetch('/k.bin');

    if (!flat || !response.ok) {
        return;
    }

    const data = await response.arrayBuffer();
    const canvas = document.createElement('canvas');
    const gl = canvas.getContext('webgl2', { alpha: true, antialias: true, premultipliedAlpha: true });

    if (!gl) {
        return;
    }

    const shaders = program(gl);
    const count = upload(gl, data);
    const uniform = (name: string): WebGLUniformLocation | null => gl.getUniformLocation(shaders, name);

    gl.useProgram(shaders);
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.CULL_FACE);
    gl.uniform3f(uniform('base'), 1.0, 0.435, 0.173);
    gl.uniform3f(uniform('rim'), 1.0, 0.8, 0.68);

    canvas.className = 'hero-3d float glow';
    canvas.setAttribute('aria-hidden', 'true');
    host.append(canvas);

    // Client sizes ignore the float animation's transform, unlike bounding boxes.
    const place = (): void => {
        const ratio = Math.min(window.devicePixelRatio || 1, 2);

        canvas.width = Math.round(canvas.clientWidth * ratio);
        canvas.height = Math.round(canvas.clientHeight * ratio);
        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.uniformMatrix4fv(uniform('projection'), false, perspective(canvas.clientWidth / canvas.clientHeight));
    };

    const distance = viewHeight / 2 / Math.tan(fov / 2);
    let targetYaw = 0;
    let targetPitch = 0;
    let yaw = 0;
    let pitch = 0;
    let frame = 0;
    let visible = true;
    let stopped = false;

    const draw = (time: number): void => {
        frame = 0;

        const sway = Math.sin(time / 2600) * 0.12;
        const scroll = Math.min(1, window.scrollY / 600) * 0.35;

        yaw += (targetYaw + sway - yaw) * 0.06;
        pitch += (targetPitch + scroll - pitch) * 0.06;

        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        gl.uniformMatrix4fv(uniform('model'), false, modelMatrix(pitch, yaw, distance));
        gl.drawElements(gl.TRIANGLES, count, gl.UNSIGNED_SHORT, 0);

        schedule();
    };

    const schedule = (): void => {
        if (!stopped && visible && !document.hidden && frame === 0) {
            frame = requestAnimationFrame(draw);
        }
    };

    const stop = (): void => {
        stopped = true;
        cancelAnimationFrame(frame);
        canvas.remove();
        flat.style.opacity = '';
    };

    window.addEventListener('pointermove', (event) => {
        const box = canvas.getBoundingClientRect();
        const dx = (event.clientX - (box.left + box.width / 2)) / window.innerWidth;
        const dy = (event.clientY - (box.top + box.height / 2)) / window.innerHeight;

        targetYaw = Math.max(-maxTilt, Math.min(maxTilt, dx * 2 * maxTilt));
        targetPitch = Math.max(-maxTilt, Math.min(maxTilt, dy * 2 * maxTilt));
    }, { passive: true });

    new IntersectionObserver(([entry]) => {
        visible = entry?.isIntersecting ?? false;
        schedule();
    }).observe(host);

    document.addEventListener('visibilitychange', schedule);
    window.addEventListener('resize', place);
    canvas.addEventListener('webglcontextlost', stop);

    place();
    schedule();

    requestAnimationFrame(() => {
        canvas.classList.add('on');
        flat.style.opacity = '0';
    });
}

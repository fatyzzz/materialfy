#version 440
// Фон историй «Итогов года»: размытые неоновые полосы на тёмном зерне. Рисуется формулой, картинок нет.
// style: 0 дуги, 1 волны, 2 кольца, 3 лепестки, 4 дымка, 5 планета, 6 полёт, 7 дуги и шар
layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;
layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    float time;
    float style;
    float aspect;    // ширина / высота
    vec4 low;        // три ступени свечения, от тёмного края к середине
    vec4 mid;
    vec4 high;
};

float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}
float wave(float x) { return 0.5 + 0.5 * cos(6.2831 * x); }

float field(vec2 p) {
    float t = time;
    // p: середина экрана — 0, высота — от -1 до 1
    if (style < 0.5 || style > 6.5) {
        float d = length(vec2(p.x * 0.62, 1.32 - abs(p.y)));
        return wave(d * 3.1 + t * 0.12) * smoothstep(1.15, 0.12, d);
    }
    if (style < 1.5) {
        vec2 q = p + 0.35 * vec2(noise(p * 1.3 + t * 0.2), noise(p * 1.3 + 7.0 - t * 0.17));
        float edge = smoothstep(0.45, 1.25, abs(q.y - q.x * 0.28));
        return edge * (0.35 + 0.65 * noise(q * 1.7 + t * 0.15));
    }
    if (style < 2.5) {
        vec2 q = vec2(p.x * 0.75, (abs(p.y) - 1.02) * 1.9);
        float d = length(q), a = atan(q.y, q.x);
        return wave(d * 1.9 - a * 0.16 - t * 0.1) * smoothstep(1.35, 0.3, d);
    }
    if (style < 3.5) {
        // два угла: левый верхний и правый нижний, между ними пусто
        vec2 q = p.x / aspect + p.y < 0.0 ? -p : p;
        float across = q.x * 0.9 - q.y * 0.55 + (q == p ? 0.0 : 0.3);
        float blade = wave(across * 1.7 + 0.12 * sin(q.y * 3.0 + t * 0.5) + t * 0.03);
        return blade * smoothstep(0.75, 1.75, q.x / aspect + q.y + 0.25 * noise(q * 2.0 + t * 0.1));
    }
    if (style < 4.5) {
        float d = min(length(p - vec2(-aspect, -1.0)), length(p - vec2(aspect, 1.0)));
        return 0.55 * smoothstep(1.5, 0.0, d + 0.3 * noise(p + t * 0.12));
    }
    if (style < 5.5) {
        float d = length(p - vec2(0.0, 2.15)) - 1.55;
        float land = smoothstep(0.48, 0.62, noise(p * 2.6 + vec2(t * 0.06, 3.0)));
        return d > 0.0 ? 0.6 * exp(-d * 4.5) : 0.25 * land + 0.75 * land * noise(p * 5.0 + 9.0);
    }
    float a = atan(p.y, p.x) * 11.0, lane = floor(a), r = length(p);
    float seed = hash(vec2(lane, 3.0)), head = fract(seed + t * (0.1 + 0.12 * seed)) * 2.2;
    float across = abs(fract(a) - 0.5) * r;
    return smoothstep(0.24, 0.0, across) * smoothstep(head + 0.02, head - 0.05, r) * smoothstep(head - 0.55, head, r) * smoothstep(0.1, 0.7, r) * step(0.45, seed)
         + 0.28 * smoothstep(0.8, 1.7, r);
}

void main() {
    vec2 p = (qt_TexCoord0 * 2.0 - 1.0) * vec2(aspect, 1.0);
    // под текстом посередине темно
    float open = smoothstep(0.3, 0.78, max(aspect < 1.0 ? 0.0 : abs(p.x) / min(aspect, 1.1), abs(p.y)));
    float f = clamp(field(p), 0.0, 1.0) * mix(0.12, 1.0, open);
    if (style > 6.5) {
        // шар с материками крутится за числом
        float r = length(p) / 0.27;
        if (r < 1.0) {
            float z = sqrt(1.0 - r * r);
            vec2 q = vec2(atan(p.x / 0.27, z) + time * 0.25, p.y / 0.27);
            f = max(f, 0.06 + 0.2 * smoothstep(0.48, 0.56, noise(q * 2.6 + 5.0)) * (0.35 + 0.65 * z));
        }
    }
    vec3 dark = vec3(0.12);
    vec3 c = mix(dark, low.rgb, smoothstep(0.05, 0.35, f));
    c = mix(c, mid.rgb, smoothstep(0.35, 0.62, f));
    c = mix(c, high.rgb, smoothstep(0.62, 0.92, f));
    c += (hash(qt_TexCoord0 * 913.0 + fract(time)) - 0.5) * 0.05;
    fragColor = vec4(c, 1.0) * qt_Opacity;
}

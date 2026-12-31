// The mini game: a ship that races through a neon tunnel by itself. Fast motion, fine detail and
// flashes everywhere, which is what makes real games hard to record.
cbuffer Frame : register(b0) {
    float2 size;
    float time;
    uint load;      // extra work per pixel, so that every graphics card is as busy as in a game
    float4 text;    // left, top, width, height of the text in pixels
    float4 meter;   // the fps display: left, top, width of a digit, height
    uint fps;
    float inset;    // in `digits`: where the 0 begins
    float strip;    // and the width of it all
    float dark;     // 1 = black, except for text
    float paused;   // 1 = shows the pause symbol
    float3 unused;
};
Texture2D words : register(t0);
Texture2D digits : register(t1); // "0123456789 FPS"

// Distance to the edge of a box with round corners, in pixels; negative inside.
float rounded(float2 p, float2 center, float2 half_size, float radius) {
    float2 d = abs(p - center) - half_size + radius;
    return length(max(d, 0)) + min(max(d.x, d.y), 0) - radius;
}

// The background of the text: dark glass with a soft shadow and a thin, light edge.
float3 glass(float3 col, float d) {
    col *= 1 - 0.35 * exp(-max(d, 0) * 0.12);
    col = lerp(col, float3(0.035, 0.045, 0.075), 0.8 * saturate(0.5 - d));
    return lerp(col, 1, 0.16 * saturate(1 - abs(d + 1)));
}

float3 panel(float3 col, float2 p, float4 box) {
    return glass(col, rounded(p, box.xy + box.zw / 2, box.zw / 2, size.y * 0.016));
}

float4 vs_main(uint id : SV_VertexID) : SV_Position {
    return float4(id == 2 ? 3 : -1, id == 1 ? 3 : -1, 0, 1);
}

float hash(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float noise(float2 p) {
    float2 i = floor(p), f = frac(p);
    f = f * f * (3 - 2 * f);
    return lerp(lerp(hash(i), hash(i + float2(1, 0)), f.x), lerp(hash(i + float2(0, 1)), hash(i + 1), f.x), f.y);
}

float3 palette(float x) {
    return 0.5 + 0.5 * cos(6.2832 * (x + float3(0.0, 0.33, 0.62)));
}

// Where the middle of the tunnel is.
float2 path(float z) {
    return float2(sin(z * 0.071) * 1.6 + sin(z * 0.19) * 0.5, cos(z * 0.093) * 1.1 + sin(z * 0.23) * 0.3);
}

float2 turn(float2 p, float a) {
    float s = sin(a), c = cos(a);
    return float2(p.x * c - p.y * s, p.x * s + p.y * c);
}

float segment(float2 p, float2 a, float2 b) {
    float2 pa = p - a, ba = b - a;
    return length(pa - ba * saturate(dot(pa, ba) / dot(ba, ba)));
}

float4 ps_main(float4 pos : SV_Position) : SV_Target {
    float2 uv = (pos.xy * 2 - size) / size.y;
    uv.y = -uv.y;
    float camera = time * 24;
    float2 here = path(camera);
    float roll = sin(time * 0.9) * 0.45;
    float2 ray = turn(uv, roll) * 0.8;

    // the wall this pixel looks at
    float z = 1 / max(length(ray), 0.02);
    [unroll] for (int k = 0; k < 5; k++) {
        z = clamp(1 / max(length(ray - (path(camera + z) - here) / z), 0.02), 0.3, 50);
    }
    float2 wall = ray * z - (path(camera + z) - here);
    float around = atan2(wall.y, wall.x) / 6.2832 + 0.5;
    float along = camera + z;
    float fade = exp(-z * 0.055);

    // panels with fine texture
    float2 cell = float2(around * 24, along * 0.9);
    float2 id = floor(cell), in_cell = frac(cell);
    float seed = hash(id + 7);
    float edge = min(min(in_cell.x, 1 - in_cell.x), min(in_cell.y, 1 - in_cell.y));
    float3 col = palette(seed * 0.35 + along * 0.004) * (0.10 + 0.25 * seed);
    col *= 0.45 + 0.75 * noise(float2(around * 420, along * 16)) + 0.35 * noise(float2(around * 1100, along * 41));
    col *= smoothstep(0.0, 0.07, edge);
    if (seed > 0.82) col += palette(seed * 3 + time * 0.5) * (0.6 + 0.4 * sin(time * 9 + seed * 50)); // lit panels
    float strips = smoothstep(0.03, 0.0, abs(frac(around * 6) - 0.5) - 0.012);
    col += palette(along * 0.01 + 0.5) * strips * step(0.35, frac(along * 0.45)) * 1.4;
    col *= fade;
    col += palette(time * 0.07) * (1 - fade) * 0.22;

    // gates that fly past; the gap turns
    float first = floor(camera / 5);
    [unroll] for (int g = 7; g >= 1; g--) {
        float at = (first + g) * 5, depth = at - camera;
        if (depth < 0.25) continue;
        float2 p = ray * depth - (path(at) - here);
        float kind = hash(float2(first + g, 3));
        float a = frac(atan2(p.y, p.x) / 6.2832 + kind + time * (kind - 0.5) * 0.6);
        float r = length(p);
        float solid = step(0.62 + 0.2 * kind, r) * step(r, 1.0) * step(0.28, a);
        float shine = exp(-abs(r - (0.62 + 0.2 * kind)) * 40) * step(0.28, a);
        float dim = exp(-depth * 0.05);
        float grit = noise(p * 38 + at);
        col = lerp(col, float3(0.07, 0.08, 0.12) * (0.5 + grit) * dim, solid);
        col += palette(kind + 0.1) * shine * dim * 2.2;
        // a target in the gap that bursts just before the ship gets there
        float2 spot = turn(float2(0.42, 0), kind * 40 + at);
        float d = length(p - spot);
        float burst = saturate((9 - depth) / 7);
        float ring = exp(-abs(d - burst * 0.9) * 26) * step(0.02, burst) * (1 - burst);
        float sparks = step(0.93, noise(turn(p - spot, burst * 2) * 26 + at)) * step(d, burst * 0.9) * (1 - burst);
        col += float3(1.0, 0.6, 0.2) * (ring * 2.5 + sparks * 2) + (depth > 9 ? exp(-d * 24) * float3(1, 0.3, 0.4) * 2 : 0);
    }

    // speed streaks
    float2 polar = float2(atan2(ray.y, ray.x) * 40, 0.5 / max(length(ray), 0.05) + time * 7);
    float streak = step(0.975, hash(float2(floor(polar.x), floor(polar.y)))) * smoothstep(0.35, 1.5, length(uv));
    col += streak * 0.55 * smoothstep(0.5, 0.0, abs(frac(polar.x) - 0.5));

    // the ship and its shots
    float2 sway = float2(sin(time * 1.7) * 0.55 + sin(time * 3.1) * 0.2, -0.48 + sin(time * 2.3) * 0.16);
    float2 p = turn(uv - sway, cos(time * 1.7) * 0.5);
    float shot = frac(time * 5);
    float2 aim = (path(camera + 14) - here) / 14 * 1.25;
    float2 from = lerp(sway + float2(0, 0.05), aim, shot), to = lerp(sway + float2(0, 0.05), aim, min(shot + 0.14, 1));
    col += float3(0.4, 1.0, 0.7) * exp(-segment(uv, from, to) * 90) * 2;
    float flame = exp(-segment(p, float2(-0.07, -0.05), float2(-0.07, -0.13 - 0.05 * hash(floor(time * 60)))) * 45)
        + exp(-segment(p, float2(0.07, -0.05), float2(0.07, -0.13 - 0.05 * hash(floor(time * 60) + 9))) * 45);
    col += float3(0.3, 0.6, 1.0) * flame * 1.8;
    float2 q = float2(abs(p.x), p.y);
    float hull = max(dot(q, normalize(float2(1.0, 0.45))) - 0.055, -q.y - 0.05);
    float wing = max(dot(q - float2(0.05, 0.0), normalize(float2(0.55, 1.0))) - 0.005, max(-q.y - 0.055, q.x - 0.2));
    float body = min(hull, wing);
    col = lerp(col, lerp(float3(0.75, 0.8, 0.9), float3(0.25, 0.3, 0.45), saturate(q.x * 7)) * (0.7 + 3 * max(p.y, 0)), smoothstep(0.004, 0.0, body));
    col += float3(0.2, 0.7, 1.0) * exp(-abs(body) * 160) * 0.6;

    // film grain and the extra work
    float extra = 0;
    [loop] for (uint i = 0; i < load; i++) {
        extra += noise(uv * (3 + (i & 15)) + float2(i * 0.37, time));
    }
    col *= 1 + (load > 0 ? extra / load - 0.5 : 0) * 0.12;
    col += (hash(pos.xy + frac(time) * 311) - 0.5) * 0.03;
    col *= 1 - 0.18 * dot(uv, uv) * 0.5;
    col = pow(saturate(col / (1 + col * 0.35)), 0.8);

    col *= 1 - dark;

    if (paused > 0) {
        float2 p = pos.xy - size / 2;
        float r = size.y * 0.13;
        col = glass(col * 0.45, length(p) - r);
        float bar = rounded(float2(abs(p.x), p.y), float2(0.24, 0) * r, float2(0.1, 0.36) * r, 0.05 * r);
        col = lerp(col, 0.96, saturate(0.5 - bar));
    }
    if (text.z > 0) {
        float2 t = pos.xy - text.xy;
        col = panel(col, pos.xy, text);
        if (all(t >= 0) && all(t < text.zw)) {
            col = lerp(col, 1, words.Load(int3(t, 0)).g);
        }
    }
    float2 m = pos.xy - meter.xy;
    uint count = fps >= 1000 ? 4 : fps >= 100 ? 3 : fps >= 10 ? 2 : 1;
    float number = count * meter.z, after = inset + 10 * meter.z; // width of the number; where " FPS" begins
    float right = number + strip - after;
    if (fps > 0) {
        col = panel(col, pos.xy, float4(meter.x - inset, meter.y, inset + right, meter.w));
    }
    if (fps > 0 && m.x >= -inset && m.x < right && m.y >= 0 && m.y < meter.w) {
        float from = 0;
        if (m.x >= number) {
            from = after + m.x - number;
        } else if (m.x >= 0) {
            uint place = min((uint)(m.x / meter.z), count - 1), digit = fps;
            [loop] for (uint n = place + 1; n < count; n++) digit /= 10;
            from = inset + (digit % 10) * meter.z + m.x - place * meter.z;
        }
        col = lerp(col, 1, digits.Load(int3(from, m.y, 0)).g * (m.x >= number ? 0.6 : 1));
    }
    return float4(col, 1);
}

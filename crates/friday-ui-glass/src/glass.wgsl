// Friday In-UI Translucent Liquid Glass WGSL Shader (v4 — Apple HIG & rust-glass optical polish)
// Optical model adapted from MasterKPG/rust-glass (MIT OR Apache-2.0) and Apple Liquid Glass
// principles for Rune's in-window `EffectSite::backdrop` + 6-mip tent-filter blur pyramid.
//
// Key optical guarantees:
// 1. Perceptual sRGB optical pipeline (matching `rust-glass` 1:1)
// 2. C1-smooth interior SDF normal (zero 45-degree corner creases)
// 3. Razor-thin (~1px) crystal specular rim with overhead + subtle dual-corner caustic glint
//    (zero fat milky inner fog, zero chalky wireframe outline, zero blurry white edge halo)
// 4. Backdrop-tinted optical specular + crisp contact shadow + translucent alpha over Win11 Acrylic

struct Uniforms {
    // [x, y, w, h] of the glass element in window device pixels
    rect: vec4<f32>,
    // [window_w, window_h, scale (ppp), corner_radius_px]
    viewport: vec4<f32>,
    // [inner_amount_px, inner_height_px, outer_amount_px, outer_height_px]
    lens: vec4<f32>,
    // [dispersion, blur_px, magnify, opacity]
    optics: vec4<f32>,
    // [face_lo, face_hi, saturation, dark_01]
    face: vec4<f32>,
    // [rim, rim_width_px, rim_base, dark_edge]
    rim_cfg: vec4<f32>,
    // [light_spill, inner_glow, inner_shadow, srgb_blend_01]
    light_cfg: vec4<f32>,
    // [shadow_alpha, shadow_radius_px, shadow_y_px, shadow_tint]
    shadow_cfg: vec4<f32>,
    // [tint_r_srgb, tint_g_srgb, tint_b_srgb, tint_a]
    tint: vec4<f32>,
    // [pass_origin_x, pass_origin_y, max_mip, brightness_boost]
    extra: vec4<f32>,
    // [body_opacity, pad, pad, pad]
    alpha_cfg: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var pyramid_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

@vertex
fn vs_fullscreen(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear_ch(c: f32) -> f32 {
    let v = clamp(c, 0.0, 1.0);
    if (v <= 0.04045) {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(srgb_to_linear_ch(c.r), srgb_to_linear_ch(c.g), srgb_to_linear_ch(c.b));
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let v = clamp(c, 0.0, 1.0);
    if (v <= 0.0031308) {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(linear_to_srgb_ch(c.r), linear_to_srgb_ch(c.g), linear_to_srgb_ch(c.b));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

fn vibrance(c: vec3<f32>, s: f32) -> vec3<f32> {
    return max(mix(vec3<f32>(luma(c)), c, s), vec3<f32>(0.0));
}

fn gauss(x: f32) -> f32 {
    return exp(-x * x);
}

// Continuous superellipse rounded rectangle SDF + C1-smooth outward normal.
// Keeps exact distance `d` and exact rim normal while smoothing the interior normal
// across the 45-degree diagonal so inner bevel shading never shows a diagonal crease.
fn sd_squircle(p: vec2<f32>, half: vec2<f32>, r_in: vec2<f32>, n: f32) -> vec3<f32> {
    let r = max(min(r_in, half), vec2<f32>(0.001));
    let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    let q = abs(p) - (half - r);
    if (q.x > 0.0 && q.y > 0.0) {
        let uq = q / r;
        let l = pow(pow(uq.x, n) + pow(uq.y, n), 1.0 / n);
        let k = pow(l, 1.0 - n);
        let g = vec2<f32>(pow(uq.x, n - 1.0), pow(uq.y, n - 1.0)) * k / r;
        let gl = max(length(g), 1e-5);
        return vec3<f32>((l - 1.0) / gl, s * g / gl);
    }
    let e = q - r;
    let d = max(e.x, e.y);
    let depth = max(-d, 0.0);
    let w = depth * 0.55;
    var n_out: vec2<f32>;
    if (w < 0.001) {
        n_out = select(vec2<f32>(0.0, s.y), vec2<f32>(s.x, 0.0), e.x > e.y);
    } else {
        let t = smoothstep(-w, w, e.x - e.y);
        let blended = vec2<f32>(s.x * t, s.y * (1.0 - t));
        n_out = blended / max(length(blended), 1e-5);
    }
    return vec3<f32>(d, n_out);
}

fn resolve_squircle_params(half: vec2<f32>, radius: f32) -> vec3<f32> {
    let min_h = min(half.x, half.y);
    let r_clamped = min(radius, min_h);
    let want = r_clamped * 1.35;
    let room = max(min_h - r_clamped, 0.0) / max(want - r_clamped, 0.01);
    let k = clamp(room, 0.0, 1.0);
    let r_eff = max(mix(r_clamped, want, k), 0.01);
    let power = mix(2.0, 2.83, k);
    return vec3<f32>(r_eff, r_eff, power);
}

fn edge_aa(d: f32) -> f32 {
    return smoothstep(0.68, -0.68, d);
}

// Quarter-circle bevel falloff: 1 at rim, falling steeply to 0 at end of curved shoulder.
fn bevel(t: f32) -> f32 {
    let x = 1.0 - clamp(t, 0.0, 1.0);
    return 1.0 - sqrt(max(1.0 - x * x, 0.0));
}

fn lens_shift(depth: f32) -> f32 {
    let outer_b = u.lens.z * bevel(depth / max(u.lens.w, 0.5));
    let inner_b = u.lens.x * bevel(depth / max(u.lens.y, 0.5));
    return outer_b - inner_b;
}

// Bicubic B-spline filter over the prefiltered sRGB+alpha mip pyramid.
fn bicubic_rgba(uv: vec2<f32>, lod: f32) -> vec4<f32> {
    let dim = vec2<f32>(textureDimensions(pyramid_tex, i32(lod)));
    let x = uv * dim - 0.5;
    let f = fract(x);
    let i = floor(x);
    let w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let w2 = 1.0 - w0 - w1 - w3;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let h0 = (i - 0.5 + w1 / g0) / dim;
    let h1 = (i + 1.5 + w3 / g1) / dim;
    let a = textureSampleLevel(pyramid_tex, samp, vec2<f32>(h0.x, h0.y), lod);
    let b = textureSampleLevel(pyramid_tex, samp, vec2<f32>(h1.x, h0.y), lod);
    let c = textureSampleLevel(pyramid_tex, samp, vec2<f32>(h0.x, h1.y), lod);
    let d = textureSampleLevel(pyramid_tex, samp, vec2<f32>(h1.x, h1.y), lod);
    return mix(mix(d, c, g0.x), mix(b, a, g0.x), g0.y);
}

fn sample_bg_rgba(p: vec2<f32>, r: f32) -> vec4<f32> {
    let sz = max(u.viewport.xy, vec2<f32>(2.0));
    let q = clamp(p, vec2<f32>(0.5), sz - 0.5);
    let uv = q / sz;
    if (r < 0.35) {
        return textureSampleLevel(pyramid_tex, samp, uv, 0.0);
    }
    let max_mip = max(u.extra.z, 1.0);
    let lod = clamp(log2(1.0 + r * 0.75), 0.0, max_mip);
    let l0 = floor(lod);
    let frac = lod - l0;
    let first = select(bicubic_rgba(uv, l0), textureSampleLevel(pyramid_tex, samp, uv, 0.0), l0 < 0.5);
    if (frac < 0.02) {
        return first;
    }
    return mix(first, bicubic_rgba(uv, min(l0 + 1.0, max_mip)), frac);
}

fn sample_bg(p: vec2<f32>, r: f32) -> vec3<f32> {
    return sample_bg_rgba(p, r).rgb;
}

fn sample_wide(p: vec2<f32>, r: f32) -> vec3<f32> {
    let sz = max(u.viewport.xy, vec2<f32>(2.0));
    let q = clamp(p, vec2<f32>(0.5), sz - 0.5);
    let max_mip = max(u.extra.z, 1.0);
    let lod = clamp(round(log2(1.0 + r * 0.75)), 0.0, max_mip);
    return bicubic_rgba(q / sz, lod).rgb;
}

@fragment
fn fs_glass(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = pos.xy + u.extra.xy;
    let half = u.rect.zw * 0.5;
    let center = u.rect.xy + half;
    let sq = resolve_squircle_params(half, u.viewport.w);
    let f = sd_squircle(p - center, half, sq.xy, sq.z);
    let d = f.x;
    let n = f.yz;
    let ppp = max(u.viewport.z, 1.0);

    // Quick discard outside glass + drop shadow margin (leaves target untouched)
    let shadow_margin = u.shadow_cfg.y * 1.8 + abs(u.shadow_cfg.z) + 4.0;
    if (d > shadow_margin) {
        discard;
    }

    let sz = max(u.viewport.xy, vec2<f32>(2.0));
    let dst_uv = clamp(p, vec2<f32>(0.5), sz - 0.5) / sz;
    let dst_raw = textureSampleLevel(pyramid_tex, samp, dst_uv, 0.0);
    let dst_pre = vec4<f32>(dst_raw.rgb * dst_raw.a, dst_raw.a);

    let cov = edge_aa(d);
    let op = clamp(u.optics.w, 0.0, 1.0);
    let dark = u.face.w;
    let min_half = min(half.x, half.y);

    // 1. Soft colored drop shadow + crisp ambient contact shadow beneath the glass
    var under = vec4<f32>(0.0);
    if (cov < 1.0 && u.shadow_cfg.x > 0.001) {
        let ds = sd_squircle(p - vec2<f32>(0.0, u.shadow_cfg.z) - center, half, sq.xy, sq.z).x;
        let soft = 1.0 / (1.0 + exp(ds / max(u.shadow_cfg.y * 0.38, 0.5)));
        let contact = exp(-max(d, 0.0) / (1.4 * ppp)) * mix(0.08, 0.22, dark) * op;
        let a = clamp(u.shadow_cfg.x * soft + contact, 0.0, 1.0) * op;
        var s_rgb = vec3<f32>(0.0);
        if (u.shadow_cfg.w > 0.0 && a > 0.004) {
            let q = p - n * (max(d, 0.0) + min_half * 0.95);
            let spread_px = max(min_half * 1.6, 10.0 * ppp);
            let bg = vibrance(sample_wide(mix(q, center, 0.55), spread_px), 2.2);
            // Keep shadows grounded and deep in dark mode, gently tinted in light mode
            s_rgb = min(bg * bg * 0.95, vec3<f32>(1.0)) * u.shadow_cfg.w * mix(1.0, 0.35, dark);
        }
        under = vec4<f32>(s_rgb * a, a);
    }
    let under_over_dst = under + dst_pre * (1.0 - under.a);

    var out = under_over_dst;
    if (cov > 0.0) {
        let depth = max(-d, 0.0);
        // Overhead studio key light gently angled from upper-left (Apple Liquid Glass / rust-glass)
        let light = normalize(vec2<f32>(-0.32, -0.95));
        let facing = dot(n, light);
        let near = max(facing, 0.0);
        let far = max(-facing, 0.0);

        // 2. Curved bevel lens refraction + chromatic dispersion
        let even = mix(1.0, -0.55, smoothstep(0.0, 0.5, far));
        let disp = u.optics.x * even;
        let base = center + (p - center) / max(u.optics.z, 0.05);
        let shift = lens_shift(depth);
        let foot = abs(1.0 - lens_shift(depth + 0.5) + lens_shift(max(depth - 0.5, 0.0)));
        // Real glass rim stays optically clearer than the frosted interior
        var blur = u.optics.y * mix(0.40, 1.0, smoothstep(0.0, max(u.lens.y, 1.0), depth));

        var c: vec3<f32>;
        var bg_a: f32 = dst_raw.a;
        let spread = abs(shift * disp);
        if (blur < 3.0 && (spread > 0.35 || foot > 1.3)) {
            var sum = vec3<f32>(0.0);
            var wsum = vec3<f32>(0.0);
            var asum = 0.0;
            let rr = max(select(blur, 0.0, blur < 1.2), min(foot * 0.09, 2.0));
            for (var i = 0; i < 8; i = i + 1) {
                let t = (f32(i) + 0.5) / 8.0;
                let sub = (f32((i * 5 + 2) % 8) + 0.5) / 8.0 - 0.5;
                let w = max(vec3<f32>(1.0) - abs(vec3<f32>(t) - vec3<f32>(0.0, 0.5, 1.0)) * 1.9, vec3<f32>(0.0));
                let hue = 1.0 - 2.0 * t;
                let k = lens_shift(max(depth + sub, 0.0)) * (1.0 + disp * hue) - sub;
                let samp_v = sample_bg_rgba(base + n * k, rr);
                sum += samp_v.rgb * w;
                wsum += w;
                asum += samp_v.a;
            }
            c = sum / max(wsum, vec3<f32>(1e-4));
            bg_a = asum / 8.0;
        } else {
            blur = max(blur, min((foot - 1.0) * 0.4, 6.0));
            let center_samp = sample_bg_rgba(base + n * shift, blur);
            bg_a = center_samp.a;
            if (spread > 0.35) {
                c = vec3<f32>(
                    sample_bg(base + n * shift * (1.0 + disp), blur).r,
                    center_samp.g,
                    sample_bg(base + n * shift * (1.0 - disp), blur).b,
                );
            } else {
                c = center_samp.rgb;
            }
        }

        // 3. Ambient light spill from surroundings onto the curved glass shoulder
        let spill_cfg = u.light_cfg.x;
        if (spill_cfg > 0.0) {
            let e = spill_cfg * mix(1.0, 0.45, dark) * exp(-depth / max(u.lens.y * 0.75, 1.0));
            if (e > 0.008) {
                let q = p + n * (u.lens.y * 0.75 + 5.0 * ppp);
                c = mix(c, vibrance(sample_wide(q, 14.0 * ppp), 1.45), e);
            }
        }

        // 4. Vibrance, sRGB range compression (preserves text contrast), and subtle neutral tint
        c = vibrance(c, mix(1.0, u.face.z, op));
        let lum = luma(c);
        let lo = mix(0.0, u.face.x, op);
        let hi = mix(1.0, u.face.y, op);
        c = vec3<f32>(lo) + c * (hi - lo);

        let ta = u.tint.a * op;
        if (ta > 0.0) {
            let toned = u.tint.rgb * (0.88 + 0.24 * lum) + vec3<f32>(0.04 * lum);
            c = mix(c, toned, ta);
        }

        // 5. Restrained optical bevel depth (tight to the curved shoulder, NEVER milky fog!)
        let body = max(min(min_half * 0.55, u.lens.y * 0.85), 2.0 * ppp);
        let eb = 1.0 - smoothstep(0.0, body, depth);
        let eb_sq = eb * eb;
        // Subtle shade on the light-facing shoulder and ultra-delicate caustic on the far shoulder
        c = c * (1.0 - u.light_cfg.z * eb_sq * near * op);
        let glow_target = mix(vec3<f32>(1.0), min(c * 1.45 + vec3<f32>(0.18), vec3<f32>(1.0)), dark);
        c = mix(c, glow_target, u.light_cfg.y * eb_sq * eb * far * op);

        // 6. Crisp dark optical refraction seam right inside the glass outline
        let sd = -d;
        let edge = gauss(max(sd - 0.15 * ppp, 0.0) / max(0.36 * ppp, 0.65));
        if (edge > 0.01 && u.rim_cfg.w > 0.0) {
            let q = mix(p - n * min_half, center, 0.8);
            let body_c = vibrance(sample_wide(q, max(min_half * 0.85, 6.0 * ppp)), 6.0);
            let k = u.rim_cfg.w * edge * op * (1.0 - 0.78 * smoothstep(0.15, 0.85, far));
            c = mix(c, body_c * mix(0.45, 0.22, dark), k);
        }

        // Subtle curved-away turning band on light glass so edges feel physically bent
        let band_w = max(min(u.lens.y * 0.50, min_half * 0.45), 2.0 * ppp);
        let band = 1.0 - smoothstep(0.0, band_w, depth);
        c = mix(c, vec3<f32>(0.0), band * band * mix(0.035, 0.0, dark) * op);

        // 7. Apple Liquid Glass / rust-glass jewel specular rim:
        //    Razor-sharp ~1px optical highlight catching the upper edge + opposing diagonal
        //    corner crystal glint, with ZERO thick white fog and ZERO chalky wireframe outline.
        let rw = max(u.rim_cfg.y, 0.72);
        let line = gauss((sd - rw * 0.50) / (rw * 0.45));
        let bevel_sheen = exp(-max(sd, 0.0) / max(rw * 1.45, 1.0));
        let profile = 0.88 * line + 0.12 * bevel_sheen * mix(1.0, 0.35, dark);

        // Directional studio reflection: crisp crystal glint on upper bevel & diagonal corners,
        // quiet receding sides so dark glass feels like real cut obsidian glass.
        let upper_catch = pow(near, 1.85);
        let lower_caustic = pow(far, 2.35) * mix(0.82, 0.48, dark);
        let diag = abs(n.x * n.y) * 2.0;
        let corner_glint = pow(diag, 1.6) * (0.36 * smoothstep(-0.15, 0.75, -n.x - n.y) + 0.24 * smoothstep(-0.15, 0.75, n.x + n.y));
        let dir = clamp(upper_catch * (1.0 - 0.28 * u.rim_cfg.w) + lower_caustic + corner_glint, 0.0, 1.0);

        let key = u.rim_cfg.z + (1.0 - u.rim_cfg.z) * dir;
        // Luminous cool-crystal specular softly tinted by refracted environment light
        let env_tint = min(vibrance(c, 1.5) * mix(1.45, 1.85, dark) + vec3<f32>(mix(0.32, 0.28, dark)), vec3<f32>(1.0));
        let rim_rgb = mix(vec3<f32>(0.96, 0.975, 1.0), env_tint, mix(0.24, 0.28, dark));
        let rim_a = clamp(u.rim_cfg.x * key * profile, 0.0, 1.0) * op;
        c = mix(c, rim_rgb, rim_a);

        // Subtle press/hover brightness boost
        c = mix(c, vec3<f32>(1.0), clamp(u.extra.w, 0.0, 1.0) * op);

        // Preserve translucency over Windows 11 Acrylic without spiking rim into a chalk outline
        let glass_a = clamp(mix(bg_a, 1.0, u.alpha_cfg.x * op) + rim_a * 0.22, 0.0, 1.0);
        let clamped = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
        let glass_pre = vec4<f32>(clamped * glass_a, glass_a);
        let a = cov * smoothstep(0.0, 0.25, op);
        out = mix(under_over_dst, glass_pre, a);
    }

    // Output matches Rune's target color space (`srgb_blend`)
    if (u.light_cfg.w < 0.5 && out.a > 1e-5) {
        let straight = clamp(out.rgb / out.a, vec3<f32>(0.0), vec3<f32>(1.0));
        return vec4<f32>(srgb_to_linear(straight) * out.a, out.a);
    }
    return out;
}

// ---- Backdrop Copy (to perceptual straight sRGB + preserved alpha) & Tent-Filter Downsample ----
struct CopyParams {
    srgb_input: f32,
    dst_w: f32,
    dst_h: f32,
    pad2: f32,
};

@group(0) @binding(0) var copy_src: texture_2d<f32>;
@group(0) @binding(1) var copy_samp: sampler;
@group(0) @binding(2) var<uniform> copy_params: CopyParams;

@fragment
fn fs_copy_srgb(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let dst_sz = max(vec2<f32>(copy_params.dst_w, copy_params.dst_h), vec2<f32>(1.0));
    let uv = pos.xy / dst_sz;
    let raw = textureSampleLevel(copy_src, copy_samp, uv, 0.0);
    let straight = select(vec3<f32>(0.0), raw.rgb / max(raw.a, 1e-4), raw.a > 1e-4);
    var rgb = straight;
    if (copy_params.srgb_input < 0.5) {
        rgb = linear_to_srgb(rgb);
    }
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(raw.a, 0.0, 1.0));
}

@fragment
fn fs_downsample(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let sz = max(vec2<f32>(textureDimensions(copy_src, 0)), vec2<f32>(1.0));
    let uv = (pos.xy * 2.0) / sz;
    let px = 1.0 / sz;
    var c = textureSampleLevel(copy_src, copy_samp, uv, 0.0) * 4.0;
    c += textureSampleLevel(copy_src, copy_samp, uv + px * vec2<f32>(-1.0, -1.0), 0.0);
    c += textureSampleLevel(copy_src, copy_samp, uv + px * vec2<f32>(1.0, -1.0), 0.0);
    c += textureSampleLevel(copy_src, copy_samp, uv + px * vec2<f32>(-1.0, 1.0), 0.0);
    c += textureSampleLevel(copy_src, copy_samp, uv + px * vec2<f32>(1.0, 1.0), 0.0);
    return c / 8.0;
}

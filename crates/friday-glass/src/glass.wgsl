// Friday Liquid Glass WGSL Shader
//
// Physically-inspired optical glass slab combining:
// - Continuous rounded-rect SDF (squircle-smooth corners)
// - Quarter-circle shoulder bevel + gentle optical dome normal field
// - Snell's law refraction + Cauchy spectral chromatic dispersion (8-band / RGB / 1-ray)
// - 13-tap Jimenez prefiltered blur pyramid with bicubic B-spline sampling
// - Background-luminance-adaptive tint & contrast veil (preserves Japanese UI text legibility)
// - Exact dielectric Fresnel reflectance + directional specular rim highlight + subtle pointer sheen
// - 4x rotated-grid supersampling along the refractive bevel rim

struct Uniforms {
    rect: vec4<f32>,      // x, y, w, h in window device px
    viewport: vec4<f32>,  // window_w, window_h, scale, corner_radius_px
    optics: vec4<f32>,    // thickness_px, bevel_px, ior, dispersion
    material: vec4<f32>,  // frost, density, dark_mode, srgb_blend
    tint: vec4<f32>,      // tint_r, tint_g, tint_b, rim_strength
    solid: vec4<f32>,     // solid_r, solid_g, solid_b, glass_enabled
    interact: vec4<f32>,  // pointer_x, pointer_y, pointer_active, quality (0=High,1=Bal,2=Red)
    extra: vec4<f32>,     // pyramid_levels, opacity, time, is_popover
    origin: vec4<f32>,    // pass_origin_x, pass_origin_y, 0, 0 (window device px)
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var backdrop_tex: texture_2d<f32>;
@group(0) @binding(2) var pyramid_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

const PI: f32 = 3.14159265;
const CONTINUOUS_K: f32 = 1.52866483;

@vertex
fn vs_fullscreen(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear_ch(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let v = max(c, 0.0);
    if (v <= 0.0031308) {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(srgb_to_linear_ch(c.r), srgb_to_linear_ch(c.g), srgb_to_linear_ch(c.b));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(linear_to_srgb_ch(c.r), linear_to_srgb_ch(c.g), linear_to_srgb_ch(c.b));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Apple-style continuous corner SDF
fn sd_continuous(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let rr = min(r, min(half.x, half.y));
    let e = CONTINUOUS_K * rr;
    let q = half - abs(p);
    let v = vec2<f32>(e) - q;
    if (v.x <= 0.0 || v.y <= 0.0) {
        return max(-q.x, -q.y);
    }
    let a = atan2(v.y, v.x) * (4.0 / PI) - 1.0;
    let a2 = a * a;
    return length(v) - e * (1.14602295 + a2 * (-0.37573161 + a2 * (0.30796609 - 0.07724354 * a2)));
}

fn glass_sdf(p: vec2<f32>) -> f32 {
    let half = u.rect.zw * 0.5;
    let center = u.rect.xy + half;
    return sd_continuous(p - center, half, u.viewport.w);
}

// Surface height profile: curved shoulder at edge rising to gentle optical dome.
fn glass_height_d(p: vec2<f32>, d: f32) -> f32 {
    let thick = u.optics.x;
    let bevel = max(u.optics.y, 1.0);
    let x = clamp(-d / bevel, 0.0, 1.0);
    let shoulder = sqrt(max(1.0 - (1.0 - x) * (1.0 - x), 0.0));
    let half = u.rect.zw * 0.5;
    let center = u.rect.xy + half;
    let rel = (p - center) / max(half, vec2<f32>(1.0));
    let dome_w = clamp(1.0 - dot(rel, rel) * 0.55, 0.0, 1.0);
    let dome = thick * 0.10 * dome_w * dome_w;
    return thick * (0.06 + 0.94 * shoulder) + dome;
}

fn glass_normal(p: vec2<f32>) -> vec3<f32> {
    let e = 0.65;
    let hx = glass_height_d(p + vec2<f32>(e, 0.0), glass_sdf(p + vec2<f32>(e, 0.0)))
           - glass_height_d(p - vec2<f32>(e, 0.0), glass_sdf(p - vec2<f32>(e, 0.0)));
    let hy = glass_height_d(p + vec2<f32>(0.0, e), glass_sdf(p + vec2<f32>(0.0, e)))
           - glass_height_d(p - vec2<f32>(0.0, e), glass_sdf(p - vec2<f32>(0.0, e)));
    return normalize(vec3<f32>(-hx / (2.0 * e), -hy / (2.0 * e), 1.0));
}

fn fresnel(cos_i: f32, n1: f32, n2: f32) -> f32 {
    let ci = clamp(cos_i, 0.0, 1.0);
    let s2 = (n1 / n2) * (n1 / n2) * (1.0 - ci * ci);
    if (s2 >= 1.0) {
        return 1.0;
    }
    let ct = sqrt(1.0 - s2);
    let rs = (n1 * ci - n2 * ct) / (n1 * ci + n2 * ct);
    let rp = (n1 * ct - n2 * ci) / (n1 * ct + n2 * ci);
    return 0.5 * (rs * rs + rp * rp);
}

// Bicubic B-spline pyramid tap (4 bilinear taps) eliminating diamond blur artifacts.
fn bspline_pyramid(uv: vec2<f32>, lod: f32) -> vec3<f32> {
    let dim = vec2<f32>(textureDimensions(pyramid_tex, i32(lod)));
    let st = uv * dim - 0.5;
    let i = floor(st);
    let f = st - i;
    let omf = 1.0 - f;
    let w0 = omf * omf * omf / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w2 = (1.0 + 3.0 * f + 3.0 * f * f - 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let g0 = w0 + w1;
    let g1 = w2 + w3;
    let h0 = (i + vec2<f32>(-1.0) + w1 / g0 + 0.5) / dim;
    let h1 = (i + vec2<f32>(1.0) + w3 / g1 + 0.5) / dim;
    let a = textureSampleLevel(pyramid_tex, samp, clamp(vec2<f32>(h0.x, h0.y), vec2<f32>(0.0), vec2<f32>(1.0)), lod).rgb;
    let b = textureSampleLevel(pyramid_tex, samp, clamp(vec2<f32>(h1.x, h0.y), vec2<f32>(0.0), vec2<f32>(1.0)), lod).rgb;
    let c = textureSampleLevel(pyramid_tex, samp, clamp(vec2<f32>(h0.x, h1.y), vec2<f32>(0.0), vec2<f32>(1.0)), lod).rgb;
    let d = textureSampleLevel(pyramid_tex, samp, clamp(vec2<f32>(h1.x, h1.y), vec2<f32>(0.0), vec2<f32>(1.0)), lod).rgb;
    return g0.y * (g0.x * a + g1.x * b) + g1.y * (g0.x * c + g1.x * d);
}

fn sample_backdrop(p_px: vec2<f32>, blur_radius: f32) -> vec3<f32> {
    let uv = clamp(p_px / max(u.viewport.xy, vec2<f32>(1.0)), vec2<f32>(0.001), vec2<f32>(0.999));
    let sharp = srgb_to_linear(textureSampleLevel(backdrop_tex, samp, uv, 0.0).rgb);
    if (blur_radius <= 0.75) {
        return sharp;
    }
    let max_lod = max(u.extra.x - 1.0, 0.0);
    let lod = clamp(log2(blur_radius) - 0.6, 0.0, max_lod);
    let l0 = floor(lod);
    let l1 = min(l0 + 1.0, max_lod);
    let b0 = srgb_to_linear(bspline_pyramid(uv, l0));
    let b1 = srgb_to_linear(bspline_pyramid(uv, l1));
    let blurred = mix(b0, b1, lod - l0);
    return mix(sharp, blurred, smoothstep(0.75, 2.5, blur_radius));
}

fn spectrum_weight(i: i32) -> vec3<f32> {
    var w = array<vec3<f32>, 8>(
        vec3<f32>(0.20, 0.00, 0.62),
        vec3<f32>(0.12, 0.02, 1.00),
        vec3<f32>(0.00, 0.22, 0.86),
        vec3<f32>(0.00, 0.62, 0.30),
        vec3<f32>(0.18, 0.92, 0.00),
        vec3<f32>(0.70, 0.62, 0.00),
        vec3<f32>(1.00, 0.20, 0.00),
        vec3<f32>(0.62, 0.00, 0.00),
    );
    return w[i];
}

fn refract_landing(p: vec2<f32>, n: vec3<f32>, zt: f32, ior: f32) -> vec2<f32> {
    let v = vec3<f32>(0.0, 0.0, -1.0);
    let r1 = refract(v, n, 1.0 / ior);
    let len = zt / max(-r1.z, 0.08);
    return p + r1.xy * len;
}

fn studio_env(dir: vec3<f32>, dark: f32) -> vec3<f32> {
    let key_dir = normalize(vec3<f32>(-0.48, -0.62, 0.62));
    let rim_dir = normalize(vec3<f32>(0.72, 0.45, 0.52));
    let k1 = smoothstep(0.68, 0.97, dot(dir, key_dir));
    let k2 = smoothstep(0.80, 0.98, dot(dir, rim_dir));
    let base = mix(vec3<f32>(0.22, 0.24, 0.28), vec3<f32>(0.03, 0.035, 0.05), dark);
    return base + vec3<f32>(0.92, 0.95, 1.0) * k1 * 1.45 + vec3<f32>(0.62, 0.74, 0.96) * k2 * 0.55;
}

fn shade_glass_sample(p: vec2<f32>) -> vec4<f32> {
    let d = glass_sdf(p);
    let cov = clamp(0.5 - d, 0.0, 1.0);
    if (cov <= 0.0) {
        return vec4<f32>(0.0);
    }

    // Solid mode fallback (when user disables Liquid Glass in Settings)
    if (u.solid.w < 0.5) {
        let sc = u.solid.rgb;
        let out_rgb = select(srgb_to_linear(sc), sc, u.material.w > 0.5);
        let a = cov * u.extra.y;
        return vec4<f32>(out_rgb * a, a);
    }

    let depth = max(-d, 0.0);
    let bevel = max(u.optics.y, 1.0);
    let zt = glass_height_d(p, d);
    let n = glass_normal(p);
    let ior = u.optics.z;
    let disp = u.optics.w;
    let frost = u.material.x;
    let density = u.material.y;
    let dark = u.material.z;
    let quality = u.interact.w;

    // Rim of real Liquid Glass stays optically clearer than the frosted body center
    let rim_clear = mix(0.32, 1.0, smoothstep(0.0, bevel * 1.35, depth));
    let blur_px = frost * rim_clear * u.viewport.z;

    var trans = vec3<f32>(0.0);
    if (quality < 0.5 && disp > 0.002 && depth < bevel * 2.2) {
        // High quality: 8-wavelength Cauchy spectral dispersion along the refractive edge
        let b_coeff = disp / (1.0 / (0.4 * 0.4) - 1.0 / (0.7 * 0.7));
        let a_coeff = ior - b_coeff / (0.55 * 0.55);
        let q_lo = refract_landing(p, n, zt, a_coeff + b_coeff / (0.7 * 0.7));
        let q_hi = refract_landing(p, n, zt, a_coeff + b_coeff / (0.4 * 0.4));
        var wsum = vec3<f32>(0.0);
        for (var i = 0; i < 8; i = i + 1) {
            let k = f32(i) / 7.0;
            let w = spectrum_weight(i);
            let q = mix(q_hi, q_lo, k);
            trans += w * sample_backdrop(q, blur_px);
            wsum += w;
        }
        trans /= wsum;
    } else if (quality < 1.5 && disp > 0.002) {
        // Balanced quality: 3-channel RGB dispersion
        let q_r = refract_landing(p, n, zt, ior - disp * 0.35);
        let q_g = refract_landing(p, n, zt, ior);
        let q_b = refract_landing(p, n, zt, ior + disp * 0.35);
        trans = vec3<f32>(
            sample_backdrop(q_r, blur_px).r,
            sample_backdrop(q_g, blur_px).g,
            sample_backdrop(q_b, blur_px).b,
        );
    } else {
        let q = refract_landing(p, n, zt, ior);
        trans = sample_backdrop(q, blur_px);
    }

    // Vibrance boost (Apple Liquid Glass color vitality before tint veil)
    let lum_raw = luma(trans);
    let sat = mix(1.22, 1.15, dark);
    trans = max(mix(vec3<f32>(lum_raw), trans, sat), vec3<f32>(0.0));

    // Luminance-adaptive contrast control so dark/light Japanese text stays legible
    // over ANY desktop wallpaper brightness (addresses P0-UI-01 Contrast Issue B)
    let wide_bg = sample_backdrop(p, 26.0 * u.viewport.z);
    let bg_luma = luma(wide_bg);
    let tint_lin = srgb_to_linear(u.tint.rgb);

    // Popover menus stay substantially denser (ADR-0143) so underlying rows never distract.
    let is_popover = u.extra.w;
    let base_veil = select(
        mix(0.46, 0.84, density),
        mix(0.80, 0.94, density),
        is_popover > 0.5,
    );
    // Dark theme over bright wallpaper boosts dark veil slightly; Light theme over dark wallpaper boosts frost veil.
    let adapt = select(
        clamp((0.55 - bg_luma) * 0.32, 0.0, 0.22),
        clamp((bg_luma - 0.22) * 0.38, 0.0, 0.24),
        dark > 0.5,
    );
    let veil_alpha = clamp(base_veil + adapt, 0.25, 0.96);

    // Subtle edge clarity: let the refractive lens shine slightly more near the bevel edge
    let edge_t = 1.0 - smoothstep(0.0, bevel * 1.15, depth);
    let body_veil = veil_alpha * mix(1.0, 0.62, edge_t * (1.0 - is_popover * 0.6));
    var col = mix(trans, tint_lin, body_veil);

    // Dielectric Fresnel reflection + directional studio environment
    let F = fresnel(n.z, 1.0, ior);
    let rr = reflect(vec3<f32>(0.0, 0.0, -1.0), n);
    let env_c = studio_env(rr, dark);
    col = col * (1.0 - F * 0.38) + env_c * F * mix(0.55, 0.42, dark);

    // Specular rim hairline + soft bevel sheen (curved light-catching glass edge)
    let rw = max(1.25 * u.viewport.z, 1.0);
    let rim_line = exp(-pow((depth - rw * 0.65) / (rw * 0.72), 2.0));
    let rim_soft = exp(-depth / max(bevel * 0.45, 2.0));
    let n2 = normalize(n.xy + vec2<f32>(1e-4));
    let light_dir = normalize(vec2<f32>(-0.55, -0.83));
    let facing_top = max(dot(n2, light_dir), 0.0);
    let facing_bot = max(dot(n2, -light_dir), 0.0);
    let dir_weight = 0.28 + 0.72 * (pow(facing_top, 1.4) + 0.45 * pow(facing_bot, 1.6));

    let rim_color = mix(vec3<f32>(1.0), vec3<f32>(0.88, 0.93, 1.0), dark);
    let rim_amt = u.tint.w * (rim_line * 0.55 + rim_soft * 0.14) * dir_weight * mix(0.85, 0.55, dark);
    col = col + rim_color * rim_amt;

    // Subtle interactive pointer sheen along the glass rim
    if (u.interact.z > 0.5) {
        let dp = (p - u.interact.xy) / max(140.0 * u.viewport.z, 1.0);
        let p_glow = exp(-dot(dp, dp) * 1.4) * (0.04 + 0.22 * rim_line);
        col = col + vec3<f32>(0.92, 0.96, 1.0) * p_glow * mix(0.6, 0.45, dark);
    }

    // Subtle dark inner contour on light glass so edge reads cleanly against bright desktop
    if (dark < 0.5) {
        let dark_line = exp(-pow(depth / max(1.1 * u.viewport.z, 1.0), 2.0));
        col = mix(col, vec3<f32>(0.02), dark_line * 0.12);
    }

    // Match Rune's sRGB-blend or linear-blend target convention
    let encoded = select(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), linear_to_srgb(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0))), u.material.w > 0.5);
    let a = cov * u.extra.y;
    return vec4<f32>(encoded * a, a);
}

@fragment
fn fs_glass(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = pos.xy + u.origin.xy;
    let d = glass_sdf(p);
    let bevel = max(u.optics.y, 1.0);
    if (d > 1.5) {
        discard;
    }
    // 4x rotated-grid supersampling along the bevel rim in High quality
    if (u.interact.w < 0.5 && u.solid.w > 0.5 && -d < bevel + 1.5) {
        let offsets = array<vec2<f32>, 4>(
            vec2<f32>(-0.125, -0.375),
            vec2<f32>(0.375, -0.125),
            vec2<f32>(0.125, 0.375),
            vec2<f32>(-0.375, 0.125),
        );
        var acc = vec4<f32>(0.0);
        for (var k = 0; k < 4; k = k + 1) {
            acc += shade_glass_sample(p + offsets[k]);
        }
        return acc * 0.25;
    }
    return shade_glass_sample(p);
}

// ---- 13-tap Jimenez Downsample Pyramid (anti-flicker, zero box aliasing) ----
@group(0) @binding(0) var down_src: texture_2d<f32>;
@group(0) @binding(1) var down_samp: sampler;

@fragment
fn fs_downsample(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let sz = vec2<f32>(textureDimensions(down_src, 0));
    let uv = (pos.xy * 2.0) / max(sz, vec2<f32>(1.0));
    let t = 1.0 / max(sz, vec2<f32>(1.0));

    let a = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(-2.0, -2.0), 0.0).rgb;
    let b = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(0.0, -2.0), 0.0).rgb;
    let c = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(2.0, -2.0), 0.0).rgb;
    let d = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(-2.0, 0.0), 0.0).rgb;
    let e = textureSampleLevel(down_src, down_samp, uv, 0.0).rgb;
    let f = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(2.0, 0.0), 0.0).rgb;
    let g = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(-2.0, 2.0), 0.0).rgb;
    let h = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(0.0, 2.0), 0.0).rgb;
    let i = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(2.0, 2.0), 0.0).rgb;
    let j = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(-1.0, -1.0), 0.0).rgb;
    let k = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(1.0, -1.0), 0.0).rgb;
    let l = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(-1.0, 1.0), 0.0).rgb;
    let m = textureSampleLevel(down_src, down_samp, uv + t * vec2<f32>(1.0, 1.0), 0.0).rgb;

    let o = e * 0.125
          + (a + c + g + i) * 0.03125
          + (b + d + f + h) * 0.0625
          + (j + k + l + m) * 0.125;
    return vec4<f32>(o, 1.0);
}

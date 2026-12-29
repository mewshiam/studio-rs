struct QuadUniform {
    // x, y, width, height in normalized [0..1] screen coords (top-left origin)
    rect: vec4<f32>,
    // u0, v0, u1, v1
    uv_crop: vec4<f32>,
    opacity: f32,
    supersample: f32,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0) var<uniform> u_quad: QuadUniform;
@group(0) @binding(1) var s_linear: sampler;
@group(0) @binding(2) var t_rgba: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
    );
    let c = corners[idx];
    let screen = u_quad.rect.xy + c * u_quad.rect.zw;
    let ndc = vec2<f32>(screen.x * 2.0 - 1.0, 1.0 - screen.y * 2.0);
    let uv = mix(u_quad.uv_crop.xy, u_quad.uv_crop.zw, c);

    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    var color: vec4<f32>;
    if (u_quad.supersample > 0.5) {
        let o0 = 0.125 * dx + 0.375 * dy;
        let o1 = -0.125 * dx - 0.375 * dy;
        let o2 = 0.375 * dx - 0.125 * dy;
        let o3 = -0.375 * dx + 0.125 * dy;
        color = (
            textureSampleLevel(t_rgba, s_linear, in.uv + o0, 0.0) +
            textureSampleLevel(t_rgba, s_linear, in.uv + o1, 0.0) +
            textureSampleLevel(t_rgba, s_linear, in.uv + o2, 0.0) +
            textureSampleLevel(t_rgba, s_linear, in.uv + o3, 0.0)
        ) * 0.25;
    } else {
        color = textureSampleLevel(t_rgba, s_linear, in.uv, 0.0);
    }
    return vec4<f32>(color.rgb, color.a * u_quad.opacity);
}

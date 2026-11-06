struct Globals {
    target_size: vec2<f32>,
    padding: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) kind: u32,
};

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) kind: u32,
};

const KIND_RECT: u32 = 0u;
const KIND_MASK: u32 = 1u;

@vertex
fn vs_main(@builtin(vertex_index) index: u32, instance: Instance) -> Varyings {
    let corner = vec2<f32>(f32(index & 1u), f32((index >> 1u) & 1u));
    let point = instance.rect.xy + corner * instance.rect.zw;
    var out: Varyings;
    out.position = vec4<f32>(
        point.x / globals.target_size.x * 2.0 - 1.0,
        1.0 - point.y / globals.target_size.y * 2.0,
        0.0,
        1.0,
    );
    out.uv = mix(instance.uv.xy, instance.uv.zw, corner);
    out.color = instance.color;
    out.kind = instance.kind;
    return out;
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0);
    if in.kind == KIND_RECT {
        return vec4<f32>(in.color.rgb * in.color.a, in.color.a);
    }
    if in.kind == KIND_MASK {
        let alpha = texel.a * in.color.a;
        return vec4<f32>(in.color.rgb * alpha, alpha);
    }
    return texel * in.color.a;
}
